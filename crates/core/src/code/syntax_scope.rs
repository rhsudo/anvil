//! Ported from the donor's `lib/syntax-scope.ts`: enclosing definitions for diff hunks, from a tree-sitter parse.
//!
//! Definitions come from each grammar's own tag query (`queries/<name>-tags.scm`, copied byte-for-byte from the
//! grammar packages at the donor's versions), with its `@reference.*` patterns dropped, and a few patterns of the
//! donor's own for what tag queries leave out: Rust `impl` blocks, TypeScript enums and namespaces, test calls
//! (`describe`, `it`, `test`), and JSON and YAML keys.
//!
//! The donor ran the wasm runtime in a worker; Anvil links the same grammar versions natively and parses on the
//! server. Lengths in `clip` count characters, not UTF-16 units, so a label with characters outside the BMP clips a
//! little later than the donor's.
//!
//! Not ported here: `rangeUnits` (conflict checks) → G13; the `imports`, `equivalent`, `noise` and `symbols` engine
//! entry points: Quiet changes and moved symbols parse on their own (`semantic_noise`, `import_noise`,
//! `moved_symbols`); the per-row query restriction only moved symbols used is dropped (every definition is collected).

use std::collections::HashMap;
use std::sync::OnceLock;
use std::time::Instant;

use regex::Regex;
use serde::{Deserialize, Serialize};
use tree_sitter::{Language, Node, Parser, Query, QueryCursor, StreamingIterator, Tree};

/// Every bundled grammar, in the order Settings lists them.
pub const SYNTAX_LANGUAGES: [SyntaxLanguage; 10] = [
    SyntaxLanguage::Typescript,
    SyntaxLanguage::Tsx,
    SyntaxLanguage::Javascript,
    SyntaxLanguage::Rust,
    SyntaxLanguage::Go,
    SyntaxLanguage::Python,
    SyntaxLanguage::Java,
    SyntaxLanguage::Csharp,
    SyntaxLanguage::Json,
    SyntaxLanguage::Yaml,
];

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SyntaxLanguage {
    Typescript,
    Tsx,
    Javascript,
    Rust,
    Go,
    Python,
    Java,
    Csharp,
    Json,
    Yaml,
}

impl SyntaxLanguage {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Typescript => "typescript",
            Self::Tsx => "tsx",
            Self::Javascript => "javascript",
            Self::Rust => "rust",
            Self::Go => "go",
            Self::Python => "python",
            Self::Java => "java",
            Self::Csharp => "csharp",
            Self::Json => "json",
            Self::Yaml => "yaml",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        SYNTAX_LANGUAGES.into_iter().find(|l| l.as_str() == s)
    }

    pub(crate) fn grammar(self) -> Language {
        match self {
            Self::Typescript => tree_sitter_typescript::LANGUAGE_TYPESCRIPT.into(),
            Self::Tsx => tree_sitter_typescript::LANGUAGE_TSX.into(),
            Self::Javascript => tree_sitter_javascript::LANGUAGE.into(),
            Self::Rust => tree_sitter_rust::LANGUAGE.into(),
            Self::Go => tree_sitter_go::LANGUAGE.into(),
            Self::Python => tree_sitter_python::LANGUAGE.into(),
            Self::Java => tree_sitter_java::LANGUAGE.into(),
            Self::Csharp => tree_sitter_c_sharp::LANGUAGE.into(),
            Self::Json => tree_sitter_json::LANGUAGE.into(),
            Self::Yaml => tree_sitter_yaml::LANGUAGE.into(),
        }
    }

    fn script(self) -> bool {
        matches!(self, Self::Typescript | Self::Tsx | Self::Javascript)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum DefinitionKind {
    Function,
    Method,
    Property,
    Class,
    Interface,
    Struct,
    Enum,
    Impl,
    Trait,
    Module,
    Type,
    Macro,
    Test,
    Key,
}

impl DefinitionKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Function => "function",
            Self::Method => "method",
            Self::Property => "property",
            Self::Class => "class",
            Self::Interface => "interface",
            Self::Struct => "struct",
            Self::Enum => "enum",
            Self::Impl => "impl",
            Self::Trait => "trait",
            Self::Module => "module",
            Self::Type => "type",
            Self::Macro => "macro",
            Self::Test => "test",
            Self::Key => "key",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SyntaxDefinition {
    pub kind: DefinitionKind,
    pub name: String,
    /// What a hunk header shows after "in", such as `resolvePaths()` or `impl StoreBridge`.
    pub label: String,
    /// The definition as one crumb of a hunk's breadcrumb: `fn save`, `impl Bridge for Store`, `save()`.
    pub crumb: String,
    /// The language's kind word that starts `crumb` (`fn`, `class`, `impl`), tinted as a keyword; none for `save()`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub crumb_keyword: Option<String>,
    /// First and last line, from 1, inclusive. Attributes, decorators and `export` belong to the definition.
    pub start: i64,
    pub end: i64,
    /// Last line of the signature: the line where the body opens, or `start` for a definition without a body.
    pub signature_end: i64,
}

/// The grammar for a path, or none for a file Anvil has no grammar for.
pub fn syntax_language(path: &str) -> Option<SyntaxLanguage> {
    let name = path.rsplit('/').next().unwrap_or(path).to_lowercase();
    if name.ends_with(".d.ts") {
        return Some(SyntaxLanguage::Typescript);
    }
    let dot = name.rfind('.').filter(|&d| d > 0)?;
    Some(match &name[dot + 1..] {
        "ts" | "mts" | "cts" => SyntaxLanguage::Typescript,
        "tsx" => SyntaxLanguage::Tsx,
        "js" | "mjs" | "cjs" | "jsx" => SyntaxLanguage::Javascript,
        "rs" => SyntaxLanguage::Rust,
        "go" => SyntaxLanguage::Go,
        "py" | "pyi" => SyntaxLanguage::Python,
        "java" => SyntaxLanguage::Java,
        "cs" => SyntaxLanguage::Csharp,
        "json" | "jsonc" => SyntaxLanguage::Json,
        "yaml" | "yml" => SyntaxLanguage::Yaml,
        _ => return None,
    })
}

/// A grammar package's `tags.scm`, by the names in `tag_queries`.
pub fn tags(name: &str) -> &'static str {
    match name {
        "typescript" => include_str!("../../queries/typescript-tags.scm"),
        "javascript" => include_str!("../../queries/javascript-tags.scm"),
        "rust" => include_str!("../../queries/rust-tags.scm"),
        "go" => include_str!("../../queries/go-tags.scm"),
        "python" => include_str!("../../queries/python-tags.scm"),
        "java" => include_str!("../../queries/java-tags.scm"),
        "csharp" => include_str!("../../queries/csharp-tags.scm"),
        _ => "",
    }
}

/// The tag query files each language's query is built from. TypeScript's adds to JavaScript's, as the grammar
/// extends JavaScript's.
pub fn tag_queries(language: SyntaxLanguage) -> &'static [&'static str] {
    use SyntaxLanguage::*;
    match language {
        Typescript | Tsx => &["javascript", "typescript"],
        Javascript => &["javascript"],
        Rust => &["rust"],
        Go => &["go"],
        Python => &["python"],
        Java => &["java"],
        Csharp => &["csharp"],
        Json | Yaml => &[],
    }
}

const TEST_CALLS: &str = r#"(call_expression
  function: [(identifier) @_test (member_expression object: (identifier) @_test property: (property_identifier) @_modifier)]
  arguments: (arguments . [(string) (template_string)] @name . [(arrow_function) (function_expression)])
  (#match? @_test "^(describe|it|test|suite|context|bench)$")) @definition.test
"#;

/// Patterns tag queries leave out. Captures follow the tag convention: `@definition.<kind>` and `@name`.
pub fn extra_query(language: SyntaxLanguage) -> String {
    use SyntaxLanguage::*;
    let script_extra = format!(
        "{TEST_CALLS}\n(public_field_definition name: (property_identifier) @name value: [(arrow_function) (function_expression)]) @definition.method\n"
    );
    match language {
        Javascript => script_extra
            .replacen("(public_field_definition", "(field_definition", 1)
            .replacen("name: (property_identifier)", "property: (property_identifier)", 1),
        Typescript | Tsx => format!(
            "{script_extra}\n(enum_declaration name: (identifier) @name) @definition.enum\n(internal_module name: (_) @name) @definition.module\n(class_declaration name: (type_identifier) @name) @definition.class\n"
        ),
        Rust => "(impl_item) @definition.impl\n".into(),
        Go | Python => String::new(),
        Java => "(enum_declaration name: (identifier) @name) @definition.enum\n(constructor_declaration name: (identifier) @name) @definition.method\n(record_declaration name: (identifier) @name) @definition.class\n".into(),
        // The tag query names only single-word namespaces, and no structs, records, enums, constructors or properties.
        Csharp => "(namespace_declaration name: (qualified_name) @name) @definition.module\n(file_scoped_namespace_declaration name: (_) @name) @definition.module\n(struct_declaration name: (identifier) @name) @definition.class\n(record_declaration name: (identifier) @name) @definition.class\n(enum_declaration name: (identifier) @name) @definition.enum\n(constructor_declaration name: (identifier) @name) @definition.method\n(property_declaration name: (identifier) @name) @definition.property\n(local_function_statement name: (identifier) @name) @definition.function\n".into(),
        Json => "(pair key: (string (string_content) @name)) @definition.key\n".into(),
        Yaml => "(block_mapping_pair key: (flow_node) @name value: (_)) @definition.key\n".into(),
    }
}

/// The top-level patterns of a query that define something. Tag queries also find references, which a scope lookup
/// never uses and which cost most of the matching time.
pub fn definition_patterns(query: &str) -> String {
    let b = query.as_bytes();
    let mut forms: Vec<&str> = Vec::new();
    let (mut depth, mut start, mut in_string) = (0i32, None::<usize>, false);
    let mut i = 0;
    while i < b.len() {
        let c = b[i];
        if in_string {
            if c == b'\\' {
                i += 1;
            } else if c == b'"' {
                in_string = false;
            }
            i += 1;
            continue;
        }
        match c {
            b'"' => in_string = true,
            b';' => {
                i = query[i..].find('\n').map_or(b.len(), |n| i + n);
            }
            b'(' | b'[' => {
                if depth == 0 {
                    start = Some(i);
                }
                depth += 1;
            }
            b')' | b']' => {
                depth -= 1;
                if depth == 0
                    && let Some(s) = start.take()
                {
                    // A quantifier or capture right after the form belongs to it.
                    let end = i + 1 + form_tail(&query[i + 1..]);
                    forms.push(&query[s..end]);
                    i = end;
                    continue;
                }
            }
            _ => {}
        }
        i += 1;
    }
    forms
        .into_iter()
        .filter(|f| f.contains("@definition."))
        .collect::<Vec<_>>()
        .join("\n\n")
}

/// `^[*+?]?(\s*@[\w.]+)*`: the length of a form's quantifier and captures.
fn form_tail(rest: &str) -> usize {
    static TAIL: OnceLock<Regex> = OnceLock::new();
    let tail = TAIL.get_or_init(|| Regex::new(r"^[*+?]?(\s*@[\w.]+)*").unwrap());
    tail.find(rest).map_or(0, |m| m.end())
}

/// The query for a language: the definition patterns of its tag queries, then the donor's own.
pub fn definition_query(language: SyntaxLanguage) -> String {
    tag_queries(language)
        .iter()
        .map(|name| definition_patterns(tags(name)))
        .chain([extra_query(language)])
        .collect::<Vec<_>>()
        .join("\n\n")
}

fn kind_by_type(node_type: &str) -> Option<DefinitionKind> {
    use DefinitionKind::*;
    Some(match node_type {
        "struct_item" | "union_item" | "struct_declaration" => Struct,
        "enum_item" | "enum_declaration" => Enum,
        "type_item" => Type,
        "trait_item" => Trait,
        "impl_item" => Impl,
        "mod_item"
        | "module"
        | "internal_module"
        | "namespace_declaration"
        | "file_scoped_namespace_declaration" => Module,
        "interface_declaration" => Interface,
        "class"
        | "class_declaration"
        | "abstract_class_declaration"
        | "class_definition"
        | "record_declaration" => Class,
        "macro_definition" => Macro,
        "method_definition"
        | "method_declaration"
        | "method_signature"
        | "abstract_method_signature"
        | "constructor_declaration"
        | "public_field_definition"
        | "field_definition" => Method,
        "property_declaration" => Property,
        "local_function_statement" => Function,
        "pair" | "block_mapping_pair" => Key,
        _ => return None,
    })
}

fn capture_kind(name: &str) -> Option<DefinitionKind> {
    use DefinitionKind::*;
    Some(match name {
        "function" => Function,
        "method" => Method,
        "property" => Property,
        "class" => Class,
        "interface" => Interface,
        "module" => Module,
        "macro" => Macro,
        "type" => Type,
        "enum" => Enum,
        "impl" => Impl,
        "test" => Test,
        "key" => Key,
        _ => return None,
    })
}

/// Kinds that hold methods, for a method's `Owner.name()` label.
fn is_owner(kind: DefinitionKind) -> bool {
    use DefinitionKind::*;
    matches!(kind, Class | Interface | Struct | Enum | Impl | Trait)
}

/// Node types whose `body` field is not named `body`.
const BODY_TYPES: &[&str] = &[
    "statement_block",
    "class_body",
    "declaration_list",
    "block",
    "field_declaration_list",
    "enum_variant_list",
    "interface_body",
    "object_type",
    "enum_body",
    "object",
    "block_node",
    "block_mapping",
    "accessor_list",
    "enum_member_declaration_list",
];

fn line(row: usize) -> i64 {
    row as i64 + 1
}

/// A node's last line: a node that ends at the start of a line ends on the line before it.
fn last_line(node: Node) -> i64 {
    let (s, e) = (node.start_position(), node.end_position());
    if e.column == 0 && e.row > s.row {
        e.row as i64
    } else {
        e.row as i64 + 1
    }
}

fn text<'a>(node: Node, src: &'a str) -> &'a str {
    &src[node.byte_range()]
}

fn is_declaration(t: &str) -> bool {
    t == "lexical_declaration" || t == "variable_declaration"
}

fn named_children(node: Node) -> Vec<Node> {
    let mut cursor = node.walk();
    node.named_children(&mut cursor).collect()
}

fn children(node: Node) -> Vec<Node> {
    let mut cursor = node.walk();
    node.children(&mut cursor).collect()
}

/// The node a definition covers: an `export`, a `const` declaration, or the attributes and decorators above it.
fn outer_node(node: Node) -> (Node, Node) {
    let mut outer = node;
    // `const f = () => {}`: the declarator's declaration, when it declares only this.
    if node.kind() == "variable_declarator"
        && let Some(parent) = node.parent()
        && is_declaration(parent.kind())
        && parent.named_child_count() == 1
    {
        outer = parent;
    }
    if let Some(p) = outer.parent().filter(|p| p.kind() == "export_statement") {
        outer = p;
    }
    if let Some(p) = outer
        .parent()
        .filter(|p| p.kind() == "decorated_definition")
    {
        outer = p;
    }
    // Rust attributes and Java annotations are siblings before the item.
    let mut first = outer;
    let mut previous = outer.prev_named_sibling();
    while let Some(p) = previous {
        if p.kind() != "attribute_item" && p.kind() != "decorator" {
            break;
        }
        if (p.end_position().row as i64) < first.start_position().row as i64 - 1 {
            break;
        }
        first = p;
        previous = p.prev_named_sibling();
    }
    (outer, first)
}

fn body_of(node: Node) -> Option<Node> {
    if let Some(field) = node
        .child_by_field_name("body")
        .or_else(|| node.child_by_field_name("value"))
    {
        if field.kind() == "arrow_function" || field.kind() == "function_expression" {
            return body_of(field);
        }
        return Some(field);
    }
    if node.kind() == "variable_declarator" || node.kind() == "lexical_declaration" {
        return None;
    }
    named_children(node)
        .into_iter()
        .find(|c| BODY_TYPES.contains(&c.kind()))
}

/// The last line of the signature: the line the body opens on, or the line before a body that starts a line.
fn signature_end(node: Node, start: i64, src: &str) -> i64 {
    let mut target = node;
    if matches!(node.kind(), "export_statement" | "decorated_definition")
        || is_declaration(node.kind())
    {
        target = named_children(node)
            .into_iter()
            .find(|c| c.kind() != "decorator" && c.kind() != "comment")
            .unwrap_or(node);
    }
    if is_declaration(target.kind()) {
        target = target.named_child(0).unwrap_or(target);
    }
    let Some(body) = body_of(target) else {
        return start;
    };
    let body_text = text(body, src);
    let opens = body_text.starts_with('{')
        || body_text.starts_with('[')
        || body.start_position().row == target.start_position().row;
    start.max(if opens {
        line(body.start_position().row)
    } else {
        body.start_position().row as i64
    })
}

fn squash(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn clip(text: &str, max: usize) -> String {
    if text.chars().count() > max {
        format!("{}…", text.chars().take(max - 1).collect::<String>())
    } else {
        text.to_string()
    }
}

/// A type's name without its generic arguments, for a method's owner.
fn bare(text: &str) -> String {
    text.split('<').next().unwrap_or("").trim().to_string()
}

fn json_string(s: &str) -> String {
    serde_json::to_string(s).unwrap_or_default()
}

fn regex(cell: &'static OnceLock<Regex>, pattern: &str) -> &'static Regex {
    cell.get_or_init(|| Regex::new(pattern).unwrap())
}

/// NUnit, Unity Test Framework, xUnit and MSTest attributes.
fn is_csharp_test(node: Node, src: &str) -> bool {
    static TEST: OnceLock<Regex> = OnceLock::new();
    let test = regex(
        &TEST,
        r"^(Test|TestCase|TestCaseSource|UnityTest|Theory|Fact|TestMethod|DataTestMethod)(Attribute)?$",
    );
    named_children(node)
        .into_iter()
        .filter(|c| c.kind() == "attribute_list")
        .flat_map(named_children)
        .any(|attribute| {
            let name = attribute
                .child_by_field_name("name")
                .map_or("", |n| text(n, src));
            test.is_match(&name[name.rfind('.').map_or(0, |d| d + 1)..])
        })
}

/// `record` or `record struct`: the words before a record's name.
fn record_keyword(node: Node, src: &str) -> String {
    static ATTRIBUTES: OnceLock<Regex> = OnceLock::new();
    let attributes = regex(&ATTRIBUTES, r"\[[^\]]*\]");
    let end = node
        .child_by_field_name("name")
        .map_or(node.start_byte(), |n| n.start_byte());
    squash(&attributes.replace_all(&src[node.start_byte()..end], ""))
        .split(' ')
        .filter(|w| matches!(*w, "record" | "struct" | "class"))
        .collect::<Vec<_>>()
        .join(" ")
}

fn is_rust_test(first: Node, node: Node, src: &str) -> bool {
    static TEST: OnceLock<Regex> = OnceLock::new();
    let test = regex(&TEST, r"^#\[\s*(\w+::)*test\b");
    let mut at = Some(first);
    while let Some(n) = at {
        if n.id() == node.id() {
            break;
        }
        if n.kind() == "attribute_item" && test.is_match(text(n, src)) {
            return true;
        }
        at = n.next_named_sibling();
    }
    false
}

struct Found<'t> {
    node: Node<'t>,
    first: Node<'t>,
    kind: DefinitionKind,
    name: String,
    rank: u8,
}

/// Every definition in a parsed file, outermost first.
pub fn collect_definitions(
    tree: &Tree,
    query: &Query,
    language: SyntaxLanguage,
    src: &str,
) -> Vec<SyntaxDefinition> {
    use DefinitionKind::*;
    use SyntaxLanguage as L;
    static GO_TEST: OnceLock<Regex> = OnceLock::new();
    let go_test = regex(&GO_TEST, r"^(Test|Benchmark|Fuzz)[A-Z_]");
    let names = query.capture_names();
    let mut found: Vec<Found> = Vec::new();
    let mut by_id: HashMap<usize, usize> = HashMap::new();
    let mut cursor = QueryCursor::new();
    let mut matches = cursor.matches(query, tree.root_node(), src.as_bytes());
    while let Some(m) = matches.next() {
        let Some(definition) = m
            .captures()
            .iter()
            .find(|c| names[c.index as usize].starts_with("definition."))
        else {
            continue;
        };
        let Some(captured) = capture_kind(&names[definition.index as usize]["definition.".len()..])
        else {
            continue;
        };
        let def = definition.node;
        let name_node = m
            .captures()
            .iter()
            .find(|c| names[c.index as usize] == "name")
            .map(|c| c.node);
        let (node, first) = outer_node(def);
        let mut kind = kind_by_type(def.kind()).unwrap_or(captured);
        if matches!(captured, Test | Method | Impl) {
            kind = captured;
        }
        let mut name = name_node.map_or(String::new(), |n| text(n, src).to_string());
        if language == L::Rust && def.kind() == "function_item" && is_rust_test(first, node, src) {
            kind = Test;
        }
        if language == L::Go && kind == Function && go_test.is_match(&name) {
            kind = Test;
        }
        if language == L::Python && matches!(kind, Function | Method) && name.starts_with("test") {
            kind = Test;
        }
        if language == L::Csharp && kind == Method && is_csharp_test(def, src) {
            kind = Test;
        }
        if language == L::Go && def.kind() == "type_spec" {
            kind = match def.child_by_field_name("type").map(|t| t.kind()) {
                Some("struct_type") => Struct,
                Some("interface_type") => Interface,
                _ => Type,
            };
        }
        let grandparent_is_class = |n: Node| {
            n.parent()
                .and_then(|p| p.parent())
                .is_some_and(|g| g.kind() == "class_definition")
        };
        if language == L::Python && kind == Function && grandparent_is_class(def) {
            kind = Method;
        }
        if language == L::Python && kind == Function && grandparent_is_class(node) {
            kind = Method;
        }
        if language == L::Rust
            && kind == Function
            && def.parent().is_some_and(|p| p.kind() == "declaration_list")
        {
            kind = Method;
        }
        if kind == Impl {
            let ty = def.child_by_field_name("type").map_or("", |t| text(t, src));
            name = match def.child_by_field_name("trait") {
                Some(t) => format!("{} for {}", squash(text(t, src)), squash(ty)),
                None => squash(ty),
            };
        }
        if kind == Test
            && let Some(n) = name_node
        {
            name = strip_quotes(text(n, src));
        }
        // The donor's own patterns and the more specific kinds win over a tag query's broader capture of the same node.
        let rank = match kind {
            Test => 3,
            Method => 2,
            _ => 1,
        };
        let entry = Found {
            node,
            first,
            kind,
            name,
            rank,
        };
        match by_id.get(&node.id()) {
            Some(&i) if found[i].rank < rank => found[i] = entry,
            Some(_) => {}
            None => {
                by_id.insert(node.id(), found.len());
                found.push(entry);
            }
        }
    }
    let mut sorted: Vec<(Found, i64, i64)> = found
        .into_iter()
        .map(|f| {
            let start = line(f.first.start_position().row);
            // `namespace Foo;` covers the rest of the file, though the declarations after it are its siblings.
            let span = if f.node.kind() == "file_scoped_namespace_declaration" {
                tree.root_node()
            } else {
                f.node
            };
            let end = start.max(last_line(span));
            (f, start, end)
        })
        .collect();
    sorted.sort_by(|a, b| a.1.cmp(&b.1).then(b.2.cmp(&a.2)));
    let mut result = Vec::with_capacity(sorted.len());
    for (i, (entry, start, end)) in sorted.iter().enumerate() {
        let owner = if matches!(entry.kind, Method | Property) {
            sorted
                .iter()
                .enumerate()
                .rev()
                .find(|(j, (o, s, e))| *j != i && is_owner(o.kind) && s <= start && e >= end)
                .map(|(_, (o, _, _))| o)
        } else {
            None
        };
        // A Go method's owner is its receiver's type: `func (s *Store) Save()` is `Store.Save()`.
        static RECEIVER: OnceLock<Regex> = OnceLock::new();
        let receiver = (entry.kind == Method && language == L::Go)
            .then(|| entry.node.child_by_field_name("receiver"))
            .flatten()
            .and_then(|r| {
                regex(&RECEIVER, r"(\w+)(\[[^\]]*\])?\s*\)\s*$")
                    .captures(text(r, src))
                    .map(|c| c[1].to_string())
            });
        let owner_name = receiver.unwrap_or_else(|| match owner {
            Some(o) if o.kind == Impl => bare(
                &o.node
                    .child_by_field_name("type")
                    .map_or(o.name.clone(), |t| text(t, src).to_string()),
            ),
            Some(o) => bare(&o.name),
            None => String::new(),
        });
        let (keyword, crumb) = crumb_of(crumb_label(
            entry.kind,
            &entry.name,
            language,
            entry.node,
            src,
        ));
        result.push(SyntaxDefinition {
            kind: entry.kind,
            name: entry.name.clone(),
            label: clip(
                &definition_label(
                    entry.kind,
                    &entry.name,
                    language,
                    entry.node,
                    &owner_name,
                    src,
                ),
                60,
            ),
            crumb,
            crumb_keyword: keyword,
            start: *start,
            end: *end,
            signature_end: (*end).min(signature_end(
                entry.node,
                line(entry.node.start_position().row),
                src,
            )),
        });
    }
    result
}

/// `replace(/^[`'"]|[`'"]$/g, '')`: one quote off each end.
fn strip_quotes(s: &str) -> String {
    let q = |c: char| matches!(c, '`' | '\'' | '"');
    let s = s.strip_prefix(q).unwrap_or(s);
    s.strip_suffix(q).unwrap_or(s).to_string()
}

fn callee(node: Node, src: &str) -> String {
    if node.kind() == "call_expression" {
        squash(
            node.child_by_field_name("function")
                .map_or("test", |f| text(f, src)),
        )
    } else {
        "test".into()
    }
}

fn definition_label(
    kind: DefinitionKind,
    name: &str,
    language: SyntaxLanguage,
    node: Node,
    owner: &str,
    src: &str,
) -> String {
    use DefinitionKind::*;
    match kind {
        Function => format!("{name}()"),
        Method if !owner.is_empty() => format!("{owner}.{name}()"),
        Method => format!("{name}()"),
        Property if !owner.is_empty() => format!("{owner}.{name}"),
        Property => name.into(),
        Test if language.script() => format!("{}({})", callee(node, src), json_string(name)),
        Test => format!("test {name}()"),
        Impl => format!("impl {name}"),
        Module => format!(
            "{} {name}",
            if language == SyntaxLanguage::Rust {
                "mod"
            } else {
                "namespace"
            }
        ),
        Key if language == SyntaxLanguage::Json => json_string(name),
        Key => format!("{name}:"),
        _ => format!("{} {name}", kind.as_str()),
    }
}

/// The node a definition names, inside an `export`, a decorator or a `const` declaration.
fn inner_node(node: Node) -> Node {
    let mut inner = node;
    loop {
        if matches!(inner.kind(), "export_statement" | "decorated_definition") {
            let next = inner
                .child_by_field_name("declaration")
                .or_else(|| inner.child_by_field_name("definition"))
                .or_else(|| named_children(inner).pop())
                .unwrap_or(inner);
            if next.id() == inner.id() {
                return inner;
            }
            inner = next;
        } else if is_declaration(inner.kind()) && inner.named_child_count() == 1 {
            inner = inner.named_child(0).unwrap_or(inner);
        } else {
            return inner;
        }
    }
}

/// A crumb as its kind word and the rest.
type CrumbParts = (Option<String>, String);

fn crumb_of((keyword, rest): CrumbParts) -> (Option<String>, String) {
    let crumb = match &keyword {
        Some(k) => clip(&format!("{k} {rest}"), 48),
        None => clip(&rest, 48),
    };
    (keyword, crumb)
}

fn crumb_label(
    kind: DefinitionKind,
    name: &str,
    language: SyntaxLanguage,
    outer: Node,
    src: &str,
) -> CrumbParts {
    use DefinitionKind::*;
    use SyntaxLanguage as L;
    let node = inner_node(outer);
    let kw = |k: &str, rest: String| (Some(k.to_string()), rest);
    let none = |rest: String| (None, rest);
    if kind == Key {
        return none(if language == L::Json {
            json_string(name)
        } else {
            format!("{name}:")
        });
    }
    if kind == Test && language.script() {
        return none(format!(
            "{} {}",
            clip(&callee(node, src), 20),
            json_string(name)
        ));
    }
    match language {
        L::Rust => match kind {
            Function | Method | Test => kw("fn", name.into()),
            Module => kw("mod", name.into()),
            Macro => kw("macro_rules!", name.into()),
            _ => kw(kind.as_str(), name.into()),
        },
        L::Go => match kind {
            Method => {
                let receiver = squash(
                    node.child_by_field_name("receiver")
                        .map_or("", |r| text(r, src)),
                );
                kw(
                    "func",
                    if receiver.is_empty() {
                        name.into()
                    } else {
                        format!("{receiver} {name}")
                    },
                )
            }
            Function | Test => kw("func", name.into()),
            _ => kw("type", name.into()),
        },
        L::Python if kind == Class => kw("class", name.into()),
        L::Python => kw("def", name.into()),
        L::Java if kind == Method => none(format!("{name}()")),
        L::Java => kw(kind.as_str(), name.into()),
        L::Csharp => match kind {
            Method | Function | Test => none(format!("{name}()")),
            Property => none(name.into()),
            Module => kw("namespace", name.into()),
            _ if node.kind() == "record_declaration" => {
                let record_struct = record_keyword(node, src).starts_with("record struct");
                kw(
                    if record_struct {
                        "record struct"
                    } else {
                        "record"
                    },
                    name.into(),
                )
            }
            _ => kw(kind.as_str(), name.into()),
        },
        _ => match kind {
            Method => none(format!("{name}()")),
            Function
                if matches!(
                    node.kind(),
                    "function_declaration" | "generator_function_declaration"
                ) =>
            {
                kw("function", format!("{name}()"))
            }
            Function => none(format!("{name}()")),
            Module => kw("namespace", name.into()),
            _ => kw(kind.as_str(), name.into()),
        },
    }
}

/// Lines (1-based, inclusive) of a tree's ERROR nodes, outermost only, and of the node each MISSING token is missing
/// from: a `}` missing at the end of the file belongs to the block it would close.
pub fn error_lines(tree: &Tree) -> Vec<(i64, i64)> {
    fn walk(n: Node, found: &mut Vec<(i64, i64)>) {
        if n.is_error() || n.is_missing() {
            let at = if n.is_missing() {
                n.parent().unwrap_or(n)
            } else {
                n
            };
            let start = line(at.start_position().row);
            found.push((start, start.max(last_line(at))));
            return;
        }
        for c in children(n) {
            if c.has_error() || c.is_missing() {
                walk(c, found);
            }
        }
    }
    let mut found = Vec::new();
    if tree.root_node().has_error() {
        walk(tree.root_node(), &mut found);
    }
    found
}

// ── Lookups ─────────────────────────────────────────────────────────────────

/// The smallest definition around lines `start`–`end`. A definition that the lines cover entirely, such as a function
/// a hunk adds, is the change itself: the definition around it is the scope.
pub fn enclosing_definition(
    definitions: &[SyntaxDefinition],
    start: i64,
    end: i64,
) -> Option<&SyntaxDefinition> {
    let mut best: Option<&SyntaxDefinition> = None;
    for d in definitions {
        if d.start > start || d.end < end {
            continue;
        }
        if d.start >= start && d.end <= end {
            continue;
        }
        if best.is_none_or(|b| d.end - d.start < b.end - b.start) {
            best = Some(d);
        }
    }
    best
}

/// Every definition around `inner`, outermost first, ending with `inner` itself: the breadcrumb of a hunk whose
/// innermost scope is `inner`, such as `mod api › impl Client › fn list`. A definition with the same lines as the one
/// inside it adds nothing and is left out.
pub fn definition_chain(
    definitions: &[SyntaxDefinition],
    inner: &SyntaxDefinition,
) -> Vec<SyntaxDefinition> {
    let mut around: Vec<&SyntaxDefinition> = definitions
        .iter()
        .filter(|d| {
            !std::ptr::eq(*d, inner)
                && d.start <= inner.start
                && d.end >= inner.end
                && (d.start < inner.start || d.end > inner.end)
        })
        .collect();
    around.sort_by(|a, b| a.start.cmp(&b.start).then(b.end.cmp(&a.end)));
    let mut chain: Vec<SyntaxDefinition> = Vec::new();
    for d in around {
        match chain.last_mut() {
            Some(last) if last.start == d.start && last.end == d.end => *last = d.clone(),
            _ => chain.push(d.clone()),
        }
    }
    chain.push(inner.clone());
    chain
}

/// The definition around a point between two lines, for lines deleted from a file whose old side is not loaded:
/// deleted lines sat between new lines `line - 1` and `line`, so their scope holds both.
pub fn enclosing_point(definitions: &[SyntaxDefinition], line: i64) -> Option<&SyntaxDefinition> {
    enclosing_definition(definitions, (line - 1).max(1), line)
}

/// "Show whole function" shows at most this many lines of a definition; longer ones show their signature.
pub const WHOLE_DEFINITION_LINES: i64 = 150;

pub fn definition_lines(d: &SyntaxDefinition) -> i64 {
    d.end - d.start + 1
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum RevealKind {
    Whole,
    Signature,
}

/// What "Show whole function" reveals around a hunk: the whole definition, or, past the cap, its signature. Lines
/// are on one side.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DefinitionReveal {
    pub kind: RevealKind,
    pub start: i64,
    pub end: i64,
}

pub fn definition_reveal(d: &SyntaxDefinition, cap: i64) -> DefinitionReveal {
    if definition_lines(d) <= cap {
        return DefinitionReveal {
            kind: RevealKind::Whole,
            start: d.start,
            end: d.end,
        };
    }
    DefinitionReveal {
        kind: RevealKind::Signature,
        start: d.start,
        end: d.start.max(d.signature_end.min(d.start + 9)),
    }
}

// ── Engine ──────────────────────────────────────────────────────────────────

/// Files larger than this are not parsed: their scopes are not worth the time and memory.
pub const SYNTAX_MAX_CHARACTERS: usize = 1_000_000;

#[derive(Clone, Debug, PartialEq)]
pub struct DefinitionsResult {
    pub definitions: Vec<SyntaxDefinition>,
    /// The tree holds an ERROR or MISSING node: the text does not parse cleanly.
    pub errors: bool,
    /// Where: the lines of each outermost ERROR or MISSING node.
    pub error_lines: Vec<(i64, i64)>,
    /// Milliseconds parsing and querying.
    pub parse: f64,
    pub query: f64,
}

/// Each language's query, built once.
pub(crate) fn query(language: SyntaxLanguage) -> &'static Query {
    static QUERIES: [OnceLock<Query>; 10] = [const { OnceLock::new() }; 10];
    let i = SYNTAX_LANGUAGES
        .iter()
        .position(|l| *l == language)
        .unwrap_or(0);
    QUERIES[i].get_or_init(|| {
        Query::new(&language.grammar(), &definition_query(language)).unwrap_or_else(|e| {
            panic!(
                "the {} definition query does not compile: {e}",
                language.as_str()
            )
        })
    })
}

/// A file's definitions. None when the parser gives up (it recovers from syntax errors, so only on a cancelled or
/// impossible parse).
pub fn definitions(language: SyntaxLanguage, src: &str) -> Option<DefinitionsResult> {
    let q = query(language);
    let mut parser = Parser::new();
    parser.set_language(&language.grammar()).ok()?;
    let t0 = Instant::now();
    let tree = parser.parse(src, None)?;
    let t1 = Instant::now();
    let definitions = collect_definitions(&tree, q, language, src);
    let errors = tree.root_node().has_error();
    Some(DefinitionsResult {
        definitions,
        errors,
        error_lines: if errors {
            error_lines(&tree)
        } else {
            Vec::new()
        },
        parse: (t1 - t0).as_secs_f64() * 1000.0,
        query: t1.elapsed().as_secs_f64() * 1000.0,
    })
}
