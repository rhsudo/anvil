//! Imports that only changed order, for the languages where order never changes the program: Rust, Java, C# and Go.
//! Ported from the donor's `lib/import-reorder.ts`, without JavaScript, TypeScript and Python: a module there runs when
//! it is imported, so its order can matter and it always shows.
//!
//! A patch hunk folds only when all of this holds, and any doubt keeps it open:
//! - Across the file, the top-level import statements before and after are the same, each as often (whitespace, and a
//!   trailing comma before a closing bracket, aside). Go compares its specs, so regrouping counts too.
//! - Every changed line of the hunk that isn't blank lies in a top-level import, alone on its lines; and so for every
//!   hunk of the file that changes an import, so a move is never half folded.
//! - Between the first import and the last moved one there are only imports, blank lines and plain comments, and no
//!   attribute or preprocessor line right above them, which would apply to whichever import comes first.
//! - No import anywhere among them is one whose place matters: a Go blank or dot import, a Go file that imports "C"
//!   (cgo reads the comment above it), a Rust `extern crate`, or one with a tool directive.

use std::collections::HashMap;
use std::sync::OnceLock;

use regex::Regex;

use crate::code::import_nodes::{ImportNode, directed};
use crate::code::import_noise::numbered;
use crate::code::syntax_scope::{SyntaxLanguage, syntax_language};
use crate::diff::gaps::{GapHunk, RowKind};

fn regex(cell: &'static OnceLock<Regex>, pattern: &str) -> &'static Regex {
    cell.get_or_init(|| Regex::new(pattern).expect("a valid pattern"))
}

fn order_free(language: SyntaxLanguage) -> bool {
    use SyntaxLanguage::*;
    matches!(language, Rust | Java | Csharp | Go)
}

/// The cheap check before any tree is read: a language the rule covers, lines removed and added, and one that could be
/// part of an import.
pub fn sort_candidate(path: &str, patch: &[GapHunk]) -> bool {
    static IMPORTISH: OnceLock<Regex> = OnceLock::new();
    let importish = regex(
        &IMPORTISH,
        r#"^\s*(?:import\b|(?:pub(?:\([^)]*\))?\s+)?use\b|(?:global\s+)?using\b|[\w.]*\s*"[^"]*"\s*(?://.*)?$|[()]\s*$)"#,
    );
    let has = |kind: RowKind| {
        patch
            .iter()
            .flat_map(|h| &h.rows)
            .any(move |r| r.kind == kind)
    };
    syntax_language(path).is_some_and(order_free)
        && has(RowKind::Add)
        && has(RowKind::Del)
        && patch
            .iter()
            .flat_map(|h| &h.rows)
            .any(|r| r.kind != RowKind::Context && importish.is_match(&r.text))
}

/// An import's text for comparison: whitespace and a trailing comma before a closing bracket aside.
fn normal(text: &str) -> String {
    static SPACES: OnceLock<Regex> = OnceLock::new();
    static AROUND: OnceLock<Regex> = OnceLock::new();
    static TRAILING: OnceLock<Regex> = OnceLock::new();
    let text = regex(&SPACES, r"\s+").replace_all(text, " ");
    let text = regex(&AROUND, r"\s*([{}()\[\],;=])\s*").replace_all(&text, "$1");
    regex(&TRAILING, r",([})\]])")
        .replace_all(&text, "$1")
        .trim()
        .to_string()
}

fn go_declaration(node: &ImportNode) -> bool {
    static IMPORT: OnceLock<Regex> = OnceLock::new();
    regex(&IMPORT, r"^import\b").is_match(&node.text)
}

/// An import whose place matters.
fn pinned(language: SyntaxLanguage, node: &ImportNode) -> bool {
    static EFFECT: OnceLock<Regex> = OnceLock::new();
    static CGO: OnceLock<Regex> = OnceLock::new();
    static CRATE: OnceLock<Regex> = OnceLock::new();
    let text = node.text.trim();
    node.directive
        || match language {
            SyntaxLanguage::Go => {
                !go_declaration(node)
                    && (regex(&EFFECT, r"^[_.]\s").is_match(text)
                        || regex(&CGO, r#"^(?:\w+\s+)?"C"$"#).is_match(text))
            }
            SyntaxLanguage::Rust => {
                regex(&CRATE, r"^extern\s+crate\b").is_match(text) || text.contains("#[")
            }
            _ => false,
        }
}

/// The narrowest of `nodes` that covers a 0-based row.
fn covering<'a>(
    nodes: impl IntoIterator<Item = &'a ImportNode>,
    row: usize,
) -> Option<&'a ImportNode> {
    nodes
        .into_iter()
        .filter(|n| (n.start_row..=n.end_row).contains(&row))
        .min_by_key(|n| n.end_row - n.start_row)
}

/// One side of the file: its text and import nodes.
#[derive(Clone, Copy)]
pub struct SideImports<'a> {
    pub text: &'a str,
    pub nodes: &'a [ImportNode],
}

impl<'a> SideImports<'a> {
    fn top(self) -> impl Iterator<Item = &'a ImportNode> {
        self.nodes.iter().filter(|n| n.top)
    }

    /// What it imports, each with how often: Go's specs, else whole statements.
    fn statements(self, language: SyntaxLanguage) -> HashMap<String, usize> {
        let mut counts = HashMap::new();
        for node in self
            .top()
            .filter(|n| language != SyntaxLanguage::Go || !go_declaration(n))
        {
            *counts.entry(normal(&node.text)).or_default() += 1;
        }
        counts
    }

    /// Whether only imports, blank lines and plain comments sit between its first import and row `last`, and nothing
    /// right above the first one applies to it.
    fn undisturbed(self, language: SyntaxLanguage, last: usize) -> bool {
        let lines: Vec<&str> = self.text.split('\n').collect();
        let plain = |line: &str| {
            let text = line.trim();
            text.is_empty()
                || (["//", "/*", "*"].iter().any(|c| text.starts_with(c))
                    && !directed(text, language))
        };
        let first = self.top().map(|n| n.start_row).min().unwrap_or(0);
        let attaches = match language {
            SyntaxLanguage::Rust => "#[",
            SyntaxLanguage::Csharp => "#",
            _ => "@",
        };
        (first..=last).all(|row| {
            covering(self.nodes, row).is_some() || lines.get(row).is_none_or(|l| plain(l))
        }) && !lines[..first.min(lines.len())]
            .iter()
            .rev()
            .find(|l| !plain(l))
            .is_some_and(|l| l.trim().starts_with(attaches))
    }
}

/// Which of a file's patch hunks only reorder imports, by the rule above.
pub fn sorted_hunks(
    language: SyntaxLanguage,
    patch: &[GapHunk],
    before: SideImports<'_>,
    after: SideImports<'_>,
) -> Vec<bool> {
    let none = vec![false; patch.len()];
    let statements = before.statements(language);
    if !order_free(language)
        || statements.is_empty()
        || statements != after.statements(language)
        || before
            .nodes
            .iter()
            .chain(after.nodes)
            .any(|n| pinned(language, n))
    {
        return none;
    }
    // The last row of an import that moved, on each side.
    let (mut last_before, mut last_after) = (None, None);
    let mut sorted = Vec::with_capacity(patch.len());
    for hunk in patch {
        let (mut in_imports, mut outside, mut changed) = (false, false, false);
        for row in numbered(hunk) {
            let (side, line, last) = match row.kind {
                RowKind::Del => (before, row.old_line, &mut last_before),
                RowKind::Add => (after, row.new_line, &mut last_after),
                RowKind::Context => continue,
            };
            if row.text.trim().is_empty() {
                continue;
            }
            changed = true;
            let at = usize::try_from(line.unwrap_or(1) - 1).unwrap_or(0);
            // Any import, top-level or not: a change in a nested one is an import change the rule can't fold.
            in_imports |= covering(side.nodes, at).is_some();
            match covering(side.top(), at).filter(|n| n.alone) {
                Some(node) => *last = (*last).max(Some(node.end_row)),
                None => outside = true,
            }
        }
        if in_imports && outside {
            return none;
        }
        sorted.push(changed && !outside);
    }
    let undisturbed = |side: SideImports<'_>, last: Option<usize>| {
        last.is_none_or(|last| side.undisturbed(language, last))
    };
    if undisturbed(before, last_before) && undisturbed(after, last_after) {
        sorted
    } else {
        none
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::code::import_noise::{ImportsRequest, file_noise_blocks};
    use crate::code::semantic_noise::NoiseKind;
    use crate::diff::gaps::{DiffRow, GapHunk};

    /// The whole file as one hunk: what both sides start and end with is context, the rest removed, then added.
    fn sorts(path: &str, before: &str, after: &str) -> bool {
        let (old, new): (Vec<&str>, Vec<&str>) =
            (before.lines().collect(), after.lines().collect());
        let same =
            |a: &mut dyn Iterator<Item = (&&str, &&str)>| a.take_while(|(x, y)| x == y).count();
        let head = same(&mut old.iter().zip(&new));
        let tail = same(&mut old[head..].iter().rev().zip(new[head..].iter().rev()));
        let row = |kind| {
            move |text: &&str| DiffRow {
                kind,
                text: (*text).to_string(),
            }
        };
        let mut rows: Vec<DiffRow> = old[..head].iter().map(row(RowKind::Context)).collect();
        rows.extend(old[head..old.len() - tail].iter().map(row(RowKind::Del)));
        rows.extend(new[head..new.len() - tail].iter().map(row(RowKind::Add)));
        rows.extend(old[old.len() - tail..].iter().map(row(RowKind::Context)));
        let patch = [GapHunk {
            old_start: 1,
            new_start: 1,
            rows,
            no_eof_old: false,
            no_eof_new: false,
        }];
        let imports = ImportsRequest {
            path,
            patch: &patch,
            before: None,
        };
        let blocks =
            file_noise_blocks(syntax_language(path).unwrap(), after, &patch, Some(imports))
                .unwrap()
                .blocks;
        blocks.iter().all(|b| b.kind == NoiseKind::SortedImports)
    }

    #[test]
    fn the_same_imports_in_another_order_fold() {
        for (path, before, after) in [
            (
                "a.rs",
                "use std::fmt;\nuse a::{B, C};\n\nfn f() {}\n",
                "use a::{\n    B,\n    C,\n};\nuse std::fmt;\n\nfn f() {}\n",
            ),
            (
                "a.go",
                "package a\n\nimport (\n\t\"strings\"\n\t\"fmt\"\n)\n",
                "package a\n\nimport (\n\t\"fmt\"\n\t\"strings\"\n)\n",
            ),
            (
                "a.go",
                "package a\n\nimport \"strings\"\nimport \"fmt\"\n\nfunc F() {}\n",
                "package a\n\nimport (\n\t\"fmt\"\n\t\"strings\"\n)\n\nfunc F() {}\n",
            ),
            (
                "A.java",
                "package p;\n\nimport java.util.List;\nimport a.b.Alpha;\n\nclass A {}\n",
                "package p;\n\nimport a.b.Alpha;\nimport java.util.List;\n\nclass A {}\n",
            ),
            (
                "A.cs",
                "using System.Linq;\nusing System;\n\nclass A {}\n",
                "using System;\nusing System.Linq;\n\nclass A {}\n",
            ),
        ] {
            assert!(sorts(path, before, after), "{path}: {before}");
        }
    }

    #[test]
    fn any_doubt_keeps_it_open() {
        for (why, path, before, after) in [
            (
                "one added",
                "a.rs",
                "use b::B;\nuse a::A;\n",
                "use a::A;\nuse a::C;\nuse b::B;\n",
            ),
            (
                "one edited",
                "a.rs",
                "use a::x;\nuse b::y;\n",
                "use b::z;\nuse a::x;\n",
            ),
            (
                "an attribute above",
                "a.rs",
                "#[cfg(test)]\nuse a::x;\nuse b::y;\n",
                "#[cfg(test)]\nuse b::y;\nuse a::x;\n",
            ),
            (
                "extern crate",
                "a.rs",
                "extern crate alloc;\nuse b::B;\nuse a::A;\n",
                "extern crate alloc;\nuse a::A;\nuse b::B;\n",
            ),
            (
                "a parse error",
                "a.rs",
                "use a::x;\nuse b::y;\nfn f( {}\n",
                "use b::y;\nuse a::x;\nfn f( {}\n",
            ),
            (
                "code between",
                "a.rs",
                "use a::x;\nfn f() {}\nuse b::y;\n",
                "use b::y;\nfn f() {}\nuse a::x;\n",
            ),
            (
                "into a function",
                "a.rs",
                "use a::x;\nuse b::y;\nfn f() {\n}\n",
                "use b::y;\nfn f() {\n    use a::x;\n}\n",
            ),
            (
                "#if",
                "A.cs",
                "using System;\n#if DEBUG\nusing D;\n#endif\nusing L;\n",
                "using L;\n#if DEBUG\nusing D;\n#endif\nusing System;\n",
            ),
            (
                "a blank import",
                "a.go",
                "package a\n\nimport (\n\t_ \"embed\"\n\t\"fmt\"\n)\n",
                "package a\n\nimport (\n\t\"fmt\"\n\t_ \"embed\"\n)\n",
            ),
            (
                "cgo",
                "a.go",
                "package a\n\n// #include <a.h>\nimport \"C\"\nimport \"fmt\"\n",
                "package a\n\nimport \"fmt\"\n// #include <a.h>\nimport \"C\"\n",
            ),
            (
                "a hidden character",
                "a.rs",
                "use b::B;\nuse a::A;\n",
                "use a::A; // \u{200B}\nuse b::B;\n",
            ),
            (
                "a sensitive file",
                "src/auth/a.rs",
                "use b::B;\nuse a::A;\n",
                "use a::A;\nuse b::B;\n",
            ),
            (
                "TypeScript",
                "a.ts",
                "import { b } from './b';\nimport { a } from './a';\n",
                "import { a } from './a';\nimport { b } from './b';\n",
            ),
            (
                "Python",
                "a.py",
                "import os\nimport json\n",
                "import json\nimport os\n",
            ),
        ] {
            assert!(!sorts(path, before, after), "{why}");
        }
    }
}
