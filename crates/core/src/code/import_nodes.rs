//! Import statements from a file's syntax tree, for Quiet changes' Imports and Reduce noise (`import_noise.rs`). A line
//! is part of an import only when an import node covers it; a line in a string or a template literal never is.
//! Ported from the donor's `lib/import-nodes.ts`.
//!
//! Columns are UTF-8 bytes, not UTF-16 units: they slice the same rows, so `alone` reads the same.

use std::sync::OnceLock;

use regex::Regex;
use serde::Serialize;
use tree_sitter::{Node, Tree};

use crate::code::semantic_noise::directive;
use crate::code::syntax_scope::SyntaxLanguage;

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ImportNode {
    /// 0-based rows, inclusive.
    pub start_row: usize,
    pub end_row: usize,
    /// Nothing but whitespace before the node on its first row, and nothing but whitespace or a comment after it.
    pub alone: bool,
    /// Never import-only: an import run for its side effects (`import 'x'`, Go `_` and `.`, a bare Python module
    /// import, `from __future__`), a re-export (`pub use`), or one with a tool directive in or after it
    /// (`// eslint-disable-line`, `// @ts-ignore`, `# noqa`): adding the line changes what a tool reports.
    pub blocked: bool,
    /// A tool directive in or after it.
    pub directive: bool,
    /// At the file's top level, not inside a function, a module or a namespace. A Go spec counts with its declaration.
    pub top: bool,
    /// The import statement (or Go spec) as written.
    pub text: String,
}

fn import_types(language: SyntaxLanguage) -> Option<&'static [&'static str]> {
    use SyntaxLanguage::*;
    Some(match language {
        Typescript | Tsx | Javascript => &["import_statement"],
        Python => &[
            "import_statement",
            "import_from_statement",
            "future_import_statement",
        ],
        Go => &["import_declaration", "import_spec"],
        Rust => &["use_declaration", "extern_crate_declaration"],
        Java => &["import_declaration"],
        Csharp => &["using_directive"],
        Json | Yaml => return None,
    })
}

fn regex(cell: &'static OnceLock<Regex>, pattern: &str) -> &'static Regex {
    cell.get_or_init(|| Regex::new(pattern).expect("a valid pattern"))
}

fn has_child(node: Node, kind: &str) -> bool {
    let mut cursor = node.walk();
    node.children(&mut cursor).any(|child| child.kind() == kind)
}

fn blocked(node: Node, text: &str, language: SyntaxLanguage) -> bool {
    static IMPORT_TYPE: OnceLock<Regex> = OnceLock::new();
    static FUTURE: OnceLock<Regex> = OnceLock::new();
    static GO_EFFECT: OnceLock<Regex> = OnceLock::new();
    use SyntaxLanguage::*;
    match language {
        // `import 'x'` has no clause: it runs the module for its effects.
        Typescript | Tsx | Javascript => {
            !has_child(node, "import_clause")
                && !regex(&IMPORT_TYPE, r"\bimport\s+type\b").is_match(text)
        }
        Python => {
            node.kind() != "import_from_statement"
                || regex(&FUTURE, r"^from\s+__future__\b").is_match(text)
        }
        Go => node.kind() == "import_spec" && regex(&GO_EFFECT, r"^\s*[_.]\s").is_match(text),
        Rust => has_child(node, "visibility_modifier"),
        _ => false,
    }
}

/// Lint and type-check directives, beyond the comments the noise comparison counts as code (`directive`).
fn lint() -> &'static Regex {
    static LINT: OnceLock<Regex> = OnceLock::new();
    regex(
        &LINT,
        r"(?i)\beslint\b|\bjshint\b|\bglobals?\s|@ts-|prettier-ignore|biome-ignore|\bnoqa\b|\bpylint\b|type:\s*ignore|\bnolint\b|\bistanbul\b|\bc8\b",
    )
}
/// Whether any comment in `text` is a directive a tool reads.
pub(crate) fn directed(text: &str, language: SyntaxLanguage) -> bool {
    static HASH: OnceLock<Regex> = OnceLock::new();
    static SLASH: OnceLock<Regex> = OnceLock::new();
    let comments = if language == SyntaxLanguage::Python {
        regex(&HASH, r"#[^\n]*")
    } else {
        regex(&SLASH, r"/\*[\s\S]*?\*/|//[^\n]*")
    };
    comments
        .find_iter(text)
        .any(|c| directive().is_match(c.as_str().trim()) || lint().is_match(c.as_str()))
}

/// Whether only import nodes (a Go declaration and its spec list) sit between a node and the file.
fn top_level(node: Node, types: &[&str]) -> bool {
    let mut above = node.parent();
    while let Some(parent) = above {
        above = parent.parent();
        if above.is_some() && !types.contains(&parent.kind()) && parent.kind() != "import_spec_list"
        {
            return false;
        }
    }
    true
}

/// Every import node of a parsed text, or none when the tree has errors.
pub fn import_nodes(tree: &Tree, language: SyntaxLanguage, text: &str) -> Option<Vec<ImportNode>> {
    static HASH_LINE: OnceLock<Regex> = OnceLock::new();
    static SLASH_LINE: OnceLock<Regex> = OnceLock::new();
    let Some(types) = import_types(language) else {
        return Some(Vec::new());
    };
    if tree.root_node().has_error() {
        return None;
    }
    let lines: Vec<&str> = text.split('\n').collect();
    let comment = if language == SyntaxLanguage::Python {
        regex(&HASH_LINE, r"^\s*(#.*)?$")
    } else {
        regex(&SLASH_LINE, r"^\s*(//.*|/\*.*)?$")
    };
    let mut nodes = Vec::new();
    let mut stack = vec![tree.root_node()];
    // Depth first, in order: children go on the stack last first.
    while let Some(node) = stack.pop() {
        if types.contains(&node.kind()) {
            let (start, end) = (node.start_position(), node.end_position());
            let node_text = &text[node.start_byte()..node.end_byte()];
            let after = lines
                .get(end.row)
                .and_then(|l| l.get(end.column..))
                .unwrap_or("");
            let before = lines
                .get(start.row)
                .and_then(|l| l.get(..start.column))
                .unwrap_or("");
            // A Go spec is as alone as its declaration, which is read separately.
            let alone = node.kind() == "import_spec"
                || (before.trim().is_empty() && comment.is_match(after));
            let directive = directed(&format!("{node_text}\n{after}"), language);
            nodes.push(ImportNode {
                start_row: start.row,
                end_row: end.row,
                alone,
                blocked: directive || blocked(node, node_text, language),
                directive,
                top: top_level(node, types),
                text: node_text.to_string(),
            });
            // Go specs sit inside their declaration; other imports hold no imports.
            if language != SyntaxLanguage::Go {
                continue;
            }
        }
        let mut cursor = node.walk();
        let children: Vec<Node> = node.named_children(&mut cursor).collect();
        stack.extend(children.into_iter().rev());
    }
    Some(nodes)
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ImportBindings {
    /// The module or path named, or none when the statement names none (a Go declaration's parentheses).
    pub module: Option<String>,
    /// Each local name and what it binds: `module#name`.
    pub pairs: Vec<(String, String)>,
}

/// A name and its optional `as` alias.
fn aliased(part: &str) -> (String, Option<String>) {
    static AS: OnceLock<Regex> = OnceLock::new();
    let mut split = regex(&AS, r"\s+as\s+").split(part);
    let name = split.next().unwrap_or("").to_string();
    (name, split.next().map(str::to_string))
}
/// The text between the first pair of equal quotes with no quote between them: `(['"`])([^'"`]*)\1`.
fn unquote(text: &str) -> Option<String> {
    let quotes: Vec<(usize, char)> = text
        .char_indices()
        .filter(|(_, c)| matches!(c, '\'' | '"' | '`'))
        .collect();
    quotes
        .windows(2)
        .find(|pair| pair[0].1 == pair[1].1)
        .map(|pair| text[pair[0].0 + 1..pair[1].0].to_string())
}

/// Expands Rust `a::{b, c::{d as e}}` into paths with an optional alias.
fn rust_paths(tree: &str, prefix: &str) -> Vec<(String, Option<String>)> {
    static GROUP: OnceLock<Regex> = OnceLock::new();
    static ALIAS: OnceLock<Regex> = OnceLock::new();
    let mut result = Vec::new();
    let mut depth = 0i64;
    let mut start = 0;
    let mut parts: Vec<&str> = Vec::new();
    for (i, c) in tree.char_indices() {
        if c == '{' {
            depth += 1;
        } else if c == '}' {
            depth -= 1;
        } else if c == ',' && depth == 0 {
            parts.push(&tree[start..i]);
            start = i + 1;
        }
    }
    parts.push(&tree[start..]);
    for raw in parts.iter().map(|p| p.trim()).filter(|p| !p.is_empty()) {
        if let Some(group) = regex(&GROUP, r"^(.*?)::\{([\s\S]*)\}$").captures(raw) {
            result.extend(rust_paths(&group[2], &format!("{prefix}{}::", &group[1])));
            continue;
        }
        if raw.starts_with('{') && raw.ends_with('}') {
            result.extend(rust_paths(&raw[1..raw.len() - 1], prefix));
            continue;
        }
        let alias = regex(&ALIAS, r"^(.*?)\s+as\s+(\w+)$").captures(raw);
        let path = alias
            .as_ref()
            .map_or(raw, |a| a.get(1).map_or("", |m| m.as_str()))
            .trim();
        if path == "self" {
            result.push((
                prefix.strip_suffix("::").unwrap_or(prefix).to_string(),
                None,
            ));
        } else {
            result.push((format!("{prefix}{path}"), alias.map(|a| a[2].to_string())));
        }
    }
    result
}

fn split_trimmed(text: &str) -> impl Iterator<Item = &str> {
    text.split(',').map(str::trim).filter(|p| !p.is_empty())
}

/// What an import statement binds, read from its text. Unknown shapes bind nothing and name no module.
pub fn import_bindings(language: SyntaxLanguage, text: &str) -> ImportBindings {
    static HASH: OnceLock<Regex> = OnceLock::new();
    static SLASH: OnceLock<Regex> = OnceLock::new();
    static SPACES: OnceLock<Regex> = OnceLock::new();
    static FROM: OnceLock<Regex> = OnceLock::new();
    static CLAUSE: OnceLock<Regex> = OnceLock::new();
    static NAMED: OnceLock<Regex> = OnceLock::new();
    static NS: OnceLock<Regex> = OnceLock::new();
    static PLAIN: OnceLock<Regex> = OnceLock::new();
    static TYPE: OnceLock<Regex> = OnceLock::new();
    static PY_FROM: OnceLock<Regex> = OnceLock::new();
    static PY_IMPORT: OnceLock<Regex> = OnceLock::new();
    static GO_IMPORT: OnceLock<Regex> = OnceLock::new();
    static GO_SPEC: OnceLock<Regex> = OnceLock::new();
    static CRATE: OnceLock<Regex> = OnceLock::new();
    static USE: OnceLock<Regex> = OnceLock::new();
    static JAVA: OnceLock<Regex> = OnceLock::new();
    static USING: OnceLock<Regex> = OnceLock::new();
    let comments = if language == SyntaxLanguage::Python {
        regex(&HASH, r"#[^\n]*")
    } else {
        regex(&SLASH, r"/\*[\s\S]*?\*/|(^|\s)//[^\n]*")
    };
    let uncommented = comments.replace_all(text, " ");
    let flat = regex(&SPACES, r"\s+").replace_all(&uncommented, " ");
    let flat = flat.trim();
    let mut pairs: Vec<(String, String)> = Vec::new();
    use SyntaxLanguage::*;
    match language {
        Typescript | Tsx | Javascript => {
            let quoted = regex(&FROM, r#"from\s*(['"][^'"]*['"])\s*;?$"#)
                .captures(flat)
                .map_or(flat, |c| c.get(1).map_or("", |m| m.as_str()));
            let module = unquote(quoted);
            let shown = module.clone().unwrap_or_else(|| "null".into());
            let clause = regex(&CLAUSE, r"^import\s+(?:type\s+)?(.*?)\s+from\s")
                .captures(flat)
                .map_or(String::new(), |c| c[1].to_string());
            let named = regex(&NAMED, r"\{(.*)\}")
                .captures(&clause)
                .map(|c| c[1].to_string());
            let rest = regex(&NAMED, r"\{(.*)\}").replace(&clause, "").to_string();
            for part in split_trimmed(&rest) {
                if let Some(ns) = regex(&NS, r"^\*\s+as\s+(\w+)$").captures(part) {
                    pairs.push((ns[1].to_string(), format!("{shown}#*")));
                } else if regex(&PLAIN, r"^[\w$]+$").is_match(part) {
                    pairs.push((part.to_string(), format!("{shown}#default")));
                }
            }
            let named = named.unwrap_or_default();
            for part in named
                .split(',')
                .map(|p| regex(&TYPE, r"^type\s+").replace(p.trim(), "").to_string())
            {
                if part.is_empty() {
                    continue;
                }
                let (name, local) = aliased(&part);
                let local = local.unwrap_or_else(|| name.clone());
                pairs.push((local.trim().to_string(), format!("{shown}#{}", name.trim())));
            }
            ImportBindings { module, pairs }
        }
        Python => {
            let Some(from) =
                regex(&PY_FROM, r"^from\s+([\w.]+)\s+import\s+\(?(.*?)\)?$").captures(flat)
            else {
                let modules: Vec<&str> = regex(&PY_IMPORT, r"^import\s+(.*)$")
                    .captures(flat)
                    .map_or("", |c| c.get(1).map_or("", |m| m.as_str()))
                    .split(',')
                    .map(str::trim)
                    .collect();
                for part in &modules {
                    let (name, local) = aliased(part);
                    if !name.is_empty() {
                        let local = local
                            .unwrap_or_else(|| name.split('.').next().unwrap_or("").to_string());
                        pairs.push((local.trim().to_string(), name.trim().to_string()));
                    }
                }
                let module = modules.first().map(|m| {
                    m.split(char::is_whitespace)
                        .next()
                        .unwrap_or("")
                        .to_string()
                });
                return ImportBindings { module, pairs };
            };
            for part in split_trimmed(&from[2]) {
                let (name, local) = aliased(part);
                let local = local.unwrap_or_else(|| name.clone());
                pairs.push((
                    local.trim().to_string(),
                    format!("{}#{}", &from[1], name.trim()),
                ));
            }
            ImportBindings {
                module: Some(from[1].to_string()),
                pairs,
            }
        }
        Go => {
            let spec_text = regex(&GO_IMPORT, r"^import\s+").replace(flat, "");
            let Some(spec) = regex(&GO_SPEC, r#"^(?:([\w.]+)\s+)?"([^"]*)"$"#).captures(&spec_text)
            else {
                return ImportBindings {
                    module: None,
                    pairs,
                };
            };
            let path = spec[2].to_string();
            let local = spec.get(1).map_or_else(
                || path.rsplit('/').next().unwrap_or(&path).to_string(),
                |m| m.as_str().to_string(),
            );
            pairs.push((local, path.clone()));
            ImportBindings {
                module: Some(path),
                pairs,
            }
        }
        Rust => {
            if let Some(krate) =
                regex(&CRATE, r"^extern crate (\w+)(?: as (\w+))?;$").captures(flat)
            {
                let local = krate
                    .get(2)
                    .unwrap_or(krate.get(1).expect("a crate"))
                    .as_str()
                    .to_string();
                return ImportBindings {
                    module: Some(krate[1].to_string()),
                    pairs: vec![(local, krate[1].to_string())],
                };
            }
            let Some(body) = regex(&USE, r"^use\s+(.*);$").captures(flat) else {
                return ImportBindings {
                    module: None,
                    pairs,
                };
            };
            let paths = rust_paths(body[1].strip_prefix("::").unwrap_or(&body[1]), "");
            for (path, alias) in &paths {
                let local = alias
                    .clone()
                    .unwrap_or_else(|| path.rsplit("::").next().unwrap_or(path).to_string());
                pairs.push((local, path.clone()));
            }
            let module = paths
                .first()
                .map(|(p, _)| p.split("::").next().unwrap_or("").to_string());
            ImportBindings { module, pairs }
        }
        Java => {
            let Some(name) =
                regex(&JAVA, r"^import\s+(?:static\s+)?([\w.]+(?:\.\*)?)\s*;$").captures(flat)
            else {
                return ImportBindings {
                    module: None,
                    pairs,
                };
            };
            let name = name[1].to_string();
            let local = name.rsplit('.').next().unwrap_or(&name).to_string();
            ImportBindings {
                module: Some(name.clone()),
                pairs: vec![(local, name)],
            }
        }
        Csharp => {
            let Some(using) = regex(
                &USING,
                r"^(?:global\s+)?using\s+(?:static\s+)?(?:(\w+)\s*=\s*)?([\w.]+)\s*;$",
            )
            .captures(flat) else {
                return ImportBindings {
                    module: None,
                    pairs,
                };
            };
            let target = using[2].to_string();
            let local = using
                .get(1)
                .map_or_else(|| format!("{target}.*"), |m| m.as_str().to_string());
            ImportBindings {
                module: Some(target.clone()),
                pairs: vec![(local, target)],
            }
        }
        Json | Yaml => ImportBindings {
            module: None,
            pairs,
        },
    }
}
