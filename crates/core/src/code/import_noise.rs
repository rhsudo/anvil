//! Quiet changes' Imports (#396): a hunk that only widens imports the file already has, by Reduce noise's rule, and
//! the comparison that applies it. Ported from the Quiet side of the donor's `lib/explanation-noise.ts` (its "Rules:
//! imports" section), with the worker's orchestration of a file's comparison from `lib/syntax-scope.ts` (`engine.noise`
//! and `engine.imports`, without moved symbols) and `lib/syntax-scope.worker.ts` (the `noise` job).
//!
//! Dropped here, with Explanation's Reduce noise (a later group): the planner prompt and its noise list
//! (`noisePlannerDirective`, `normalizePlannerNoise`), `toolReadComment`, `noiseRequests`, `classifiedNoise`,
//! `quietReason`, `ruleNoise`, `changedRange`, `applyNoise`, `contextOnlyHunks`, `normalizeNoiseReduction`,
//! `leftOutLabel`, `savedNoiseLevel` and `noiseLevelChanged`. The moved-symbol fingerprints the donor's `noise` reads
//! from the same trees are the moved-symbols port's (`classify_noise`'s `trees` reader takes them).
//!
//! Differences in form: the donor memoised what the old file imports per `FileImports` object (a `WeakMap`), because
//! each hunk asked again; `import_blocks` reads it once and hands it to every hunk. `isBuiltin` asked `name in
//! globalThis` of the JavaScript runtime it ran in; `JS_GLOBALS` is that list, as Node's `globalThis` (own and
//! inherited names) gives it, taken once with a one-off script.

use std::collections::HashSet;
use std::sync::OnceLock;

use regex::Regex;

use crate::code::import_nodes::{ImportNode, import_bindings, import_nodes};
use crate::code::import_order::{SideImports, sort_candidate, sorted_hunks};
use crate::code::semantic_noise::{
    NOISE_MAX_CHARACTERS, NoiseBlock, NoiseKind, block_key, change_blocks, classify_noise,
    kept_open, noise_parser,
};
use crate::code::syntax_scope::{SyntaxLanguage, syntax_language};
use crate::diff::gaps::{GapHunk, RowKind};
use crate::diff::token_marks::{LineMarks, line_marks};

fn regex(cell: &'static OnceLock<Regex>, pattern: &str) -> &'static Regex {
    cell.get_or_init(|| Regex::new(pattern).expect("a valid pattern"))
}

/// A hunk row with its line numbers on each side: an added row has only a new line, a deleted one only an old line.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LineRow {
    pub kind: RowKind,
    pub text: String,
    pub old_line: Option<i64>,
    pub new_line: Option<i64>,
}

/// A hunk's rows with their line numbers on each side, from its header and content.
pub fn hunk_lines(hunk_header: &str, content: &str) -> Vec<LineRow> {
    static HEADER: OnceLock<Regex> = OnceLock::new();
    let Some(header) =
        regex(&HEADER, r"^@@ -(\d+)(?:,(\d+))? \+(\d+)(?:,(\d+))? @@").captures(hunk_header)
    else {
        return Vec::new();
    };
    let number = |i: usize| header[i].parse::<i64>().unwrap_or(0);
    let empty = |i: usize| i64::from(header.get(i).is_some_and(|m| m.as_str() == "0"));
    let mut old_line = number(1) + empty(2);
    let mut new_line = number(3) + empty(4);
    let mut rows = Vec::new();
    for line in content.split('\n') {
        let text = line.get(1..).unwrap_or("").to_string();
        match line.chars().next() {
            Some('+') => {
                rows.push(LineRow {
                    kind: RowKind::Add,
                    text,
                    old_line: None,
                    new_line: Some(new_line),
                });
                new_line += 1;
            }
            Some('-') => {
                rows.push(LineRow {
                    kind: RowKind::Del,
                    text,
                    old_line: Some(old_line),
                    new_line: None,
                });
                old_line += 1;
            }
            Some(' ') | None => {
                rows.push(LineRow {
                    kind: RowKind::Context,
                    text,
                    old_line: Some(old_line),
                    new_line: Some(new_line),
                });
                old_line += 1;
                new_line += 1;
            }
            _ => {}
        }
    }
    rows
}

/// The languages whose widening the rule can prove: TS/JS named specifiers, a Go package spec, a Rust `use`, a Java
/// single-type import. Python never (`from … import` runs the module), nor C# `using`, nor any other language.
fn widening(language: SyntaxLanguage) -> bool {
    use SyntaxLanguage::*;
    matches!(language, Typescript | Tsx | Javascript | Go | Rust | Java)
}

/// The cheap check before the syntax tree is read: a language the rule covers, and a hunk (`rows`, of a modified file)
/// that only adds lines.
pub fn import_candidate(path: &str, rows: &[LineRow]) -> bool {
    if !syntax_language(path).is_some_and(widening) {
        return false;
    }
    !rows.iter().any(|row| row.kind == RowKind::Del)
        && rows
            .iter()
            .any(|row| row.kind == RowKind::Add && !row.text.trim().is_empty())
}

/// A package's public entry file: its imports are its API.
pub fn is_package_entry(path: &str) -> bool {
    static ENTRY: OnceLock<Regex> = OnceLock::new();
    regex(
        &ENTRY,
        r"(?i)(^|/)(__init__\.py|index\.(?:[cm]?[jt]sx?)|mod\.rs|lib\.rs)$",
    )
    .is_match(path)
}

/// Names a language defines without an import: binding one by import shadows it.
fn builtins(language: SyntaxLanguage) -> &'static str {
    match language {
        SyntaxLanguage::Go => {
            "append cap clear close complex copy delete imag len make max min new panic print println real recover any bool byte comparable complex64 complex128 error float32 float64 int int8 int16 int32 int64 rune string uint uint8 uint16 uint32 uint64 uintptr true false iota nil"
        }
        SyntaxLanguage::Rust => {
            "Option Some None Result Ok Err Vec String Box ToString ToOwned Into From TryFrom TryInto Iterator IntoIterator Extend Default Clone Copy Send Sync Sized Unpin Drop Fn FnMut FnOnce Eq PartialEq Ord PartialOrd AsRef AsMut DoubleEndedIterator ExactSizeIterator FromIterator Debug Hash"
        }
        SyntaxLanguage::Java => {
            "Object String Integer Long Short Byte Double Float Boolean Character Number Math System Thread Runnable Exception RuntimeException Error Throwable Iterable Comparable CharSequence StringBuilder Class Enum Record Void Override Deprecated FunctionalInterface SuppressWarnings"
        }
        _ => "",
    }
}
/// `name in globalThis` in the donor's JavaScript runtime (see the module header).
const JS_GLOBALS: [&str; 153] = [
    "AbortController",
    "AbortSignal",
    "AggregateError",
    "Array",
    "ArrayBuffer",
    "AsyncDisposableStack",
    "Atomics",
    "BigInt",
    "BigInt64Array",
    "BigUint64Array",
    "Blob",
    "Boolean",
    "BroadcastChannel",
    "Buffer",
    "ByteLengthQueuingStrategy",
    "CloseEvent",
    "CompressionStream",
    "CountQueuingStrategy",
    "Crypto",
    "CryptoKey",
    "CustomEvent",
    "DOMException",
    "DataView",
    "Date",
    "DecompressionStream",
    "DisposableStack",
    "Error",
    "ErrorEvent",
    "EvalError",
    "Event",
    "EventTarget",
    "File",
    "FinalizationRegistry",
    "Float16Array",
    "Float32Array",
    "Float64Array",
    "FormData",
    "Function",
    "Headers",
    "Infinity",
    "Int16Array",
    "Int32Array",
    "Int8Array",
    "Intl",
    "Iterator",
    "JSON",
    "Map",
    "Math",
    "MessageChannel",
    "MessageEvent",
    "MessagePort",
    "NaN",
    "Navigator",
    "Number",
    "Object",
    "Performance",
    "PerformanceEntry",
    "PerformanceMark",
    "PerformanceMeasure",
    "PerformanceObserver",
    "PerformanceObserverEntryList",
    "PerformanceResourceTiming",
    "Promise",
    "Proxy",
    "QuotaExceededError",
    "RangeError",
    "ReadableByteStreamController",
    "ReadableStream",
    "ReadableStreamBYOBReader",
    "ReadableStreamBYOBRequest",
    "ReadableStreamDefaultController",
    "ReadableStreamDefaultReader",
    "ReferenceError",
    "Reflect",
    "RegExp",
    "Request",
    "Response",
    "Set",
    "SharedArrayBuffer",
    "Storage",
    "String",
    "SubtleCrypto",
    "SuppressedError",
    "Symbol",
    "SyntaxError",
    "Temporal",
    "TextDecoder",
    "TextDecoderStream",
    "TextEncoder",
    "TextEncoderStream",
    "TransformStream",
    "TransformStreamDefaultController",
    "TypeError",
    "URIError",
    "URL",
    "URLPattern",
    "URLSearchParams",
    "Uint16Array",
    "Uint32Array",
    "Uint8Array",
    "Uint8ClampedArray",
    "WeakMap",
    "WeakRef",
    "WeakSet",
    "WebAssembly",
    "WebSocket",
    "WritableStream",
    "WritableStreamDefaultController",
    "WritableStreamDefaultWriter",
    "__defineGetter__",
    "__defineSetter__",
    "__lookupGetter__",
    "__lookupSetter__",
    "__proto__",
    "atob",
    "btoa",
    "clearImmediate",
    "clearInterval",
    "clearTimeout",
    "console",
    "constructor",
    "crypto",
    "decodeURI",
    "decodeURIComponent",
    "encodeURI",
    "encodeURIComponent",
    "escape",
    "eval",
    "fetch",
    "global",
    "globalThis",
    "hasOwnProperty",
    "isFinite",
    "isNaN",
    "isPrototypeOf",
    "localStorage",
    "navigator",
    "parseFloat",
    "parseInt",
    "performance",
    "process",
    "propertyIsEnumerable",
    "queueMicrotask",
    "sessionStorage",
    "setImmediate",
    "setInterval",
    "setTimeout",
    "structuredClone",
    "toLocaleString",
    "toString",
    "undefined",
    "unescape",
    "valueOf",
];
fn is_builtin(language: SyntaxLanguage, name: &str) -> bool {
    static SCRIPT: OnceLock<Regex> = OnceLock::new();
    use SyntaxLanguage::*;
    match language {
        Typescript | Tsx | Javascript => {
            JS_GLOBALS.contains(&name)
                || regex(
                    &SCRIPT,
                    r"^(Promise|Map|Set|WeakMap|WeakSet|Symbol|Proxy|Reflect|JSON|Intl|Record|Partial|Required|Readonly|Pick|Omit|Exclude|Extract|ReturnType|Parameters|Awaited|NonNullable|InstanceType|window|document|navigator|process|Buffer|require|module|exports|global|globalThis|console|fetch|Response|Request|Headers|URL|Event|Element|Node|HTMLElement)$",
                )
                .is_match(name)
        }
        _ => builtins(language).split(' ').any(|b| b == name),
    }
}

/// Go's standard library has no dot in its path's first element; any other path is a module.
fn go_package(path: &str) -> Option<&str> {
    path.split('/')
        .next()
        .unwrap_or("")
        .contains('.')
        .then_some(path)
}

/// A file's import nodes on both sides (`import_nodes.rs`), rows counted from 0.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FileImports {
    pub before: Vec<ImportNode>,
    pub after: Vec<ImportNode>,
}

/// The path a Rust or Java binding sits in: everything before its last segment.
fn parent_of<'a>(source: &'a str, separator: &str) -> &'a str {
    source.rfind(separator).map_or("", |i| &source[..i])
}

/// A TS/JS import that binds only types: `import type …`, or braces whose every specifier is `type X`. The module never
/// loads at run time, so a value import from it is a new runtime dependency.
fn type_only(text: &str) -> bool {
    static COMMENTS: OnceLock<Regex> = OnceLock::new();
    static SPACES: OnceLock<Regex> = OnceLock::new();
    static IMPORT_TYPE: OnceLock<Regex> = OnceLock::new();
    static CLAUSE: OnceLock<Regex> = OnceLock::new();
    static BRACES: OnceLock<Regex> = OnceLock::new();
    static TYPE: OnceLock<Regex> = OnceLock::new();
    let uncommented = regex(&COMMENTS, r"/\*[\s\S]*?\*/|//[^\n]*").replace_all(text, " ");
    let flat = regex(&SPACES, r"\s+").replace_all(&uncommented, " ");
    let flat = flat.trim();
    if regex(&IMPORT_TYPE, r"^import\s+type\b").is_match(flat) {
        return true;
    }
    let clause = regex(&CLAUSE, r"^import\s+(.*?)\s+from\s")
        .captures(flat)
        .map_or(String::new(), |c| c[1].to_string());
    let named = regex(&BRACES, r"^\{(.*)\}$")
        .captures(clause.trim())
        .map_or(String::new(), |c| c[1].to_string());
    let specifiers: Vec<&str> = named
        .split(',')
        .map(str::trim)
        .filter(|p| !p.is_empty())
        .collect();
    !specifiers.is_empty()
        && specifiers
            .iter()
            .all(|part| regex(&TYPE, r"^type\s").is_match(part))
}

/// What the old file imports and names, read once per file: a file's hunks each ask.
struct OldFile {
    modules: HashSet<String>,
    pairs: HashSet<(String, String)>,
    parents: HashSet<String>,
    words: HashSet<String>,
}
fn read_old_file(language: SyntaxLanguage, imports: &FileImports, before_text: &str) -> OldFile {
    static WORDS: OnceLock<Regex> = OnceLock::new();
    let script = matches!(
        language,
        SyntaxLanguage::Typescript | SyntaxLanguage::Tsx | SyntaxLanguage::Javascript
    );
    let separator = if language == SyntaxLanguage::Rust {
        "::"
    } else {
        "."
    };
    let bindings: Vec<_> = imports
        .before
        .iter()
        .filter(|node| !script || !type_only(&node.text))
        .map(|node| import_bindings(language, &node.text))
        .collect();
    OldFile {
        modules: bindings
            .iter()
            .filter_map(|b| b.module.clone())
            .filter(|m| !m.is_empty())
            .collect(),
        pairs: bindings
            .iter()
            .flat_map(|b| b.pairs.iter().cloned())
            .collect(),
        parents: bindings
            .iter()
            .flat_map(|b| {
                b.pairs
                    .iter()
                    .map(|(_, source)| parent_of(source, separator).to_string())
            })
            .collect(),
        words: regex(&WORDS, r"[\p{L}_$][\p{L}\p{N}_$]*")
            .find_iter(before_text)
            .map(|m| m.as_str().to_string())
            .collect(),
    }
}

/// Whether a hunk of a modified file (`rows`, with their line numbers) only widens imports the file already has, the
/// one import change the rule can prove harmless: every changed line is an addition lying alone in an import node, and
/// each added binding is a plain name, new to the file (no shadowing of an import, a global, a builtin or a local), from
/// a module the file already loads at run time. False otherwise: removals, swaps, reorders, aliases, type-only imports,
/// side effects, re-exports, tool directives, entry files, Python, C#, a file with no syntax tree.
pub fn import_only_hunk(
    path: &str,
    rows: &[LineRow],
    imports: Option<&FileImports>,
    before_text: Option<&str>,
) -> bool {
    let (Some(language), Some(imports), Some(before_text)) =
        (syntax_language(path), imports, before_text)
    else {
        return false;
    };
    only_widens(path, language, rows, imports, before_text, &mut None)
}

/// `import_only_hunk` with the old file read at most once per caller: `old` holds it once read.
fn only_widens(
    path: &str,
    language: SyntaxLanguage,
    rows: &[LineRow],
    imports: &FileImports,
    before_text: &str,
    old: &mut Option<OldFile>,
) -> bool {
    static AS: OnceLock<Regex> = OnceLock::new();
    static TYPE: OnceLock<Regex> = OnceLock::new();
    static QUOTED: OnceLock<Regex> = OnceLock::new();
    static BLOCK: OnceLock<Regex> = OnceLock::new();
    static STATIC: OnceLock<Regex> = OnceLock::new();
    if !import_candidate(path, rows) || is_package_entry(path) {
        return false;
    }
    let script = matches!(
        language,
        SyntaxLanguage::Typescript | SyntaxLanguage::Tsx | SyntaxLanguage::Javascript
    );
    let mut touched: Vec<usize> = Vec::new();
    for row in rows {
        if row.kind != RowKind::Add || row.text.trim().is_empty() {
            continue;
        }
        let line = row.new_line.unwrap_or(0) - 1;
        let covering: Vec<usize> = (0..imports.after.len())
            .filter(|&i| {
                imports.after[i].start_row as i64 <= line && line <= imports.after[i].end_row as i64
            })
            .collect();
        if covering.is_empty()
            || covering
                .iter()
                .any(|&i| !imports.after[i].alone || imports.after[i].blocked)
        {
            return false;
        }
        let span = |i: usize| imports.after[i].end_row - imports.after[i].start_row;
        let narrowest = covering
            .iter()
            .copied()
            .reduce(|a, b| if span(b) < span(a) { b } else { a });
        if let Some(i) = narrowest.filter(|i| !touched.contains(i)) {
            touched.push(i);
        }
    }
    if touched.is_empty() {
        return false;
    }
    let old = old.get_or_insert_with(|| read_old_file(language, imports, before_text));
    let separator = if language == SyntaxLanguage::Rust {
        "::"
    } else {
        "."
    };
    let mut added = 0;
    for &index in &touched {
        let node = &imports.after[index];
        let bindings = import_bindings(language, &node.text);
        if regex(&AS, r"\bas\b").is_match(&node.text)
            || (script && regex(&TYPE, r"\btype\b").is_match(&node.text))
        {
            return false;
        }
        if language == SyntaxLanguage::Go {
            // A plain package spec added to an existing block, from the standard library: never a new dependency.
            let Some(module) = bindings.module.as_deref().filter(|m| !m.is_empty()) else {
                return false;
            };
            if !regex(&QUOTED, r#"^\s*""#).is_match(&node.text) || go_package(module).is_some() {
                return false;
            }
            let block_re = regex(&BLOCK, r"^import\s*\(");
            let block = imports.after.iter().enumerate().find(|(i, decl)| {
                *i != index && decl.start_row <= node.start_row && node.end_row <= decl.end_row
            });
            if !block.is_some_and(|(_, b)| block_re.is_match(&b.text))
                || !imports.before.iter().any(|o| block_re.is_match(&o.text))
            {
                return false;
            }
        } else if script {
            let Some(module) = bindings.module.as_deref().filter(|m| !m.is_empty()) else {
                return false;
            };
            if !old.modules.contains(module) {
                return false;
            }
            if bindings
                .pairs
                .iter()
                .any(|(_, source)| source.ends_with("#default") || source.ends_with("#*"))
            {
                return false;
            }
        } else if language == SyntaxLanguage::Java
            && regex(&STATIC, r"\bstatic\b|\*").is_match(&node.text)
        {
            return false;
        }
        let shown = bindings.module.clone().unwrap_or_else(|| "null".into());
        for (local, source) in &bindings.pairs {
            if old.pairs.contains(&(local.clone(), source.clone())) {
                continue;
            }
            added += 1;
            if old.words.contains(local) || is_builtin(language, local) {
                return false;
            }
            if language == SyntaxLanguage::Rust || language == SyntaxLanguage::Java {
                let parent = parent_of(source, separator);
                if parent.is_empty() || !old.parents.contains(parent) {
                    return false;
                }
                let rest = &source[parent.len()..];
                let rest = rest
                    .strip_prefix("::")
                    .or_else(|| rest.strip_prefix('.'))
                    .unwrap_or(rest);
                if rest != local {
                    return false;
                }
            } else if script && *source != format!("{shown}#{local}") {
                return false;
            }
        }
    }
    added > 0
}

/// A hunk's rows with their line numbers on each side, as `hunk_lines` gives a diff hunk's.
pub fn numbered(hunk: &GapHunk) -> Vec<LineRow> {
    let (mut old_line, mut new_line) = (hunk.old_start, hunk.new_start);
    hunk.rows
        .iter()
        .map(|row| {
            let text = row.text.clone();
            match row.kind {
                RowKind::Add => {
                    new_line += 1;
                    LineRow {
                        kind: RowKind::Add,
                        text,
                        old_line: None,
                        new_line: Some(new_line - 1),
                    }
                }
                RowKind::Del => {
                    old_line += 1;
                    LineRow {
                        kind: RowKind::Del,
                        text,
                        old_line: Some(old_line - 1),
                        new_line: None,
                    }
                }
                RowKind::Context => {
                    old_line += 1;
                    new_line += 1;
                    LineRow {
                        kind: RowKind::Context,
                        text,
                        old_line: Some(old_line - 1),
                        new_line: Some(new_line - 1),
                    }
                }
            }
        })
        .collect()
}

/// Whether any of a modified file's patch hunks passes the import pre-filter: only then are its import nodes read.
pub fn import_candidates(path: &str, patch: &[GapHunk]) -> bool {
    patch
        .iter()
        .any(|hunk| import_candidate(path, &numbered(hunk)))
}

/// Quiet changes' Imports, by the rule above. The rule reads the file's patch hunks, as the host groups them and as
/// Reduce noise reads them, never a view's, whose grouping follows its context lines. Each code block of `blocks` (any
/// view's, of the same diff) that is a change block of an import-only patch hunk becomes `imports`. A file with no
/// import nodes or no old text changes nothing.
pub fn import_blocks(
    path: &str,
    patch: &[GapHunk],
    blocks: &[NoiseBlock],
    imports: Option<&FileImports>,
    before: Option<&str>,
) -> Vec<NoiseBlock> {
    let (Some(imports), Some(before), Some(language)) = (imports, before, syntax_language(path))
    else {
        return blocks.to_vec();
    };
    let mut old: Option<OldFile> = None;
    let quiet =
        keys_of(patch.iter().filter(|hunk| {
            only_widens(path, language, &numbered(hunk), imports, before, &mut old)
        }));
    quieted(blocks, &quiet, NoiseKind::Imports)
}

/// The change blocks of these patch hunks, by key.
fn keys_of<'a>(hunks: impl Iterator<Item = &'a GapHunk>) -> HashSet<String> {
    hunks
        .flat_map(|hunk| change_blocks(std::slice::from_ref(hunk)))
        .map(|b| block_key(b.old_start, b.new_start))
        .collect()
}

/// `blocks`, with the code among `quiet` made `kind`.
fn quieted(blocks: &[NoiseBlock], quiet: &HashSet<String>, kind: NoiseKind) -> Vec<NoiseBlock> {
    blocks
        .iter()
        .map(|block| {
            let mut block = block.clone();
            if block.kind == NoiseKind::Code
                && quiet.contains(&block_key(block.old_start, block.new_start))
            {
                block.kind = kind;
            }
            block
        })
        .collect()
}

/// Which sides' import nodes a comparison reads from its own trees: both, or only the new one when the caller has the
/// real old text (a topic's few hunks cannot rebuild it).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WithImports {
    None,
    Both,
    After,
}

/// Import nodes read from a comparison's trees.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NoiseImports {
    pub before: Option<Vec<ImportNode>>,
    pub after: Vec<ImportNode>,
    pub before_text: String,
    pub after_text: String,
}

/// A comparison's blocks, with the marks inside them and the import nodes it read when asked.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NoiseResult {
    pub blocks: Vec<NoiseBlock>,
    pub marks: LineMarks,
    pub imports: Option<NoiseImports>,
}

/// The syntax engine's `noise`: formatting-only and comment-only changes (`classify_noise`), each change block of
/// `hunks`, from the new side's text; with `with_imports`, the import nodes from the same two trees.
pub fn noise(
    language: SyntaxLanguage,
    after: &str,
    hunks: &[GapHunk],
    with_imports: WithImports,
) -> NoiseResult {
    let mut imports: Option<NoiseImports> = None;
    let mut marks = LineMarks::new();
    let Some(mut parser) = noise_parser(language) else {
        let blocks = classify_without_parser(hunks);
        return NoiseResult {
            blocks,
            marks,
            imports,
        };
    };
    let mut read = |texts: &crate::code::semantic_noise::ComparisonTexts,
                    before: Option<&tree_sitter::Tree>,
                    now: Option<&tree_sitter::Tree>| {
        let (Some(before_tree), Some(after_tree)) = (before, now) else {
            return;
        };
        marks = line_marks(texts, &change_blocks(hunks), before_tree, after_tree);
        if with_imports == WithImports::None {
            return;
        }
        let after_nodes = import_nodes(after_tree, language, &texts.after);
        let before_nodes = if with_imports == WithImports::Both {
            import_nodes(before_tree, language, &texts.before)
        } else {
            None
        };
        if let Some(after_nodes) = after_nodes
            && (before_nodes.is_some() || with_imports == WithImports::After)
        {
            imports = Some(NoiseImports {
                before: before_nodes,
                after: after_nodes,
                before_text: texts.before.clone(),
                after_text: texts.after.clone(),
            });
        }
    };
    let blocks = classify_noise(&mut parser, language, after, hunks, Some(&mut read));
    NoiseResult {
        blocks,
        marks,
        imports,
    }
}

/// Every block code, for a grammar that would not load.
fn classify_without_parser(hunks: &[GapHunk]) -> Vec<NoiseBlock> {
    change_blocks(hunks)
        .into_iter()
        .map(|b| NoiseBlock {
            old_start: b.old_start,
            old_count: b.old_count,
            new_start: b.new_start,
            new_count: b.new_count,
            kind: NoiseKind::Code,
            reason: Some("parse-error"),
        })
        .collect()
}

/// The syntax engine's `imports`: the import statements of a text; none when it does not parse.
pub fn imports(language: SyntaxLanguage, text: &str) -> Option<Vec<ImportNode>> {
    let mut parser = noise_parser(language)?;
    let tree = parser.parse(text, None)?;
    import_nodes(&tree, language, text)
}

/// A noise comparison's blocks with the rule applied. Whole hunks rebuild the old text, so its import nodes come from
/// the comparison's trees. A topic's few hunks cannot: its old text (`before`) comes from the view and is parsed here,
/// and without it nothing changes.
pub fn with_import_blocks(
    language: SyntaxLanguage,
    path: &str,
    patch: &[GapHunk],
    before: Option<&str>,
    result: &NoiseResult,
) -> Vec<NoiseBlock> {
    let Some(found) = &result.imports else {
        return result.blocks.clone();
    };
    let old = match before {
        None => found.before.clone(),
        Some(text) => self::imports(language, text),
    };
    let Some(old) = old else {
        return result.blocks.clone();
    };
    let imports = FileImports {
        before: old,
        after: found.after.clone(),
    };
    let before = before.unwrap_or(&found.before_text);
    let blocks = import_blocks(path, patch, &result.blocks, Some(&imports), Some(before));
    let sorted = sorted_hunks(
        language,
        patch,
        SideImports {
            text: before,
            nodes: &imports.before,
        },
        SideImports {
            text: &found.after_text,
            nodes: &imports.after,
        },
    );
    let hunks = patch.iter().zip(sorted).filter(|(_, sorted)| *sorted);
    let quiet = keys_of(hunks.map(|(hunk, _)| hunk));
    quieted(&blocks, &quiet, NoiseKind::SortedImports)
}

/// What a comparison is asked about a file's imports: its path, its patch hunks (the host's), and for a topic's few
/// hunks the file's real old text.
#[derive(Clone, Copy, Debug)]
pub struct ImportsRequest<'a> {
    pub path: &'a str,
    pub patch: &'a [GapHunk],
    pub before: Option<&'a str>,
}

/// What comparing a file's two sides says of its changes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FileComparison {
    pub blocks: Vec<NoiseBlock>,
    pub marks: LineMarks,
}

/// One file's Quiet changes, as the donor's syntax worker answers a `noise` job: each change block of `hunks` (the
/// view's) classified from the new side's text, with Imports by the rule when `imports` is given and a patch hunk could
/// be import-only or only reorder them, and what must always show kept as code; and the marks inside them. None for a
/// file the comparison skips: larger than `NOISE_MAX_CHARACTERS`.
pub fn file_noise_blocks(
    language: SyntaxLanguage,
    after: &str,
    hunks: &[GapHunk],
    imports: Option<ImportsRequest<'_>>,
) -> Option<FileComparison> {
    if after.len() > NOISE_MAX_CHARACTERS {
        return None;
    }
    let path = imports.map_or("", |r| r.path);
    let imports =
        imports.filter(|r| import_candidates(r.path, r.patch) || sort_candidate(r.path, r.patch));
    let with = match imports {
        None => WithImports::None,
        Some(r) if r.before.is_none() => WithImports::Both,
        Some(_) => WithImports::After,
    };
    let result = noise(language, after, hunks, with);
    let blocks = match imports {
        Some(r) => with_import_blocks(language, r.path, r.patch, r.before, &result),
        None => result.blocks,
    };
    Some(FileComparison {
        blocks: kept_open(path, hunks, blocks),
        marks: result.marks,
    })
}
