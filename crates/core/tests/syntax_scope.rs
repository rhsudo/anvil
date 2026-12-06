//! Ported from the donor's `tests/syntax-scope.test.ts`: all 19 cases. Enclosing definitions with the real
//! tree-sitter runtime and the donor's grammar versions, and the rules that turn them into hunk headers and reveals.
//!
//! Differences in form, not in what is checked:
//! - The donor loaded wasm grammars into a worker engine; here `definitions` parses natively. The "every bundled
//!   grammar loads" `before` hook is `every_grammar_loads`, now with C# too.
//! - Patches built with jsdiff's `structuredPatch` are built with `similar` (`support/syntax_scope_fixture.rs`).
//! - The perf case logs its timings and checks the definition counts; its 250 ms budget is logged, not enforced, as
//!   `plan.md` says for perf budgets.
//! - Added here: `tag_queries_are_the_donors`, which pins the copied `queries/*-tags.scm` to the donor manifest's
//!   SHA-256.

#[path = "support/syntax_scope_fixture.rs"]
mod fixture;

use anvil_core::code::syntax_scope::*;
use anvil_core::diff::gaps::*;
use anvil_core::diff::hunk_scopes::*;
use anvil_core::diff::show_scope::{SCOPE_CONTEXT_BUDGET, SCOPE_JOIN_LINES, show_scope_plan};
use fixture::*;
use sha2::{Digest, Sha256};

fn defs(language: SyntaxLanguage, source: &str) -> Vec<SyntaxDefinition> {
    definitions(language, source).expect("parses").definitions
}
/// The label of the scope around lines `start`–`end`.
fn label_at(list: &[SyntaxDefinition], start: i64) -> Option<String> {
    enclosing_definition(list, start, start).map(|d| d.label.clone())
}
fn line_of(lines: &[&str], text: &str) -> i64 {
    lines
        .iter()
        .position(|l| *l == text)
        .unwrap_or_else(|| panic!("Missing line: {text}")) as i64
        + 1
}
fn line_of_s(lines: &[String], text: &str) -> i64 {
    lines
        .iter()
        .position(|l| l == text)
        .unwrap_or_else(|| panic!("Missing line: {text}")) as i64
        + 1
}
/// The breadcrumb of the scope around a line, outermost first.
fn chain_of(list: &[SyntaxDefinition], start: i64) -> Vec<String> {
    enclosing_definition(list, start, start)
        .map(|inner| {
            definition_chain(list, inner)
                .into_iter()
                .map(|d| d.crumb)
                .collect()
        })
        .unwrap_or_default()
}
fn keywords_of(list: &[SyntaxDefinition], start: i64) -> Vec<(Option<String>, String)> {
    enclosing_definition(list, start, start)
        .map(|inner| {
            definition_chain(list, inner)
                .into_iter()
                .map(|d| (d.crumb_keyword, d.crumb))
                .collect()
        })
        .unwrap_or_default()
}
fn kw(k: Option<&str>, c: &str) -> (Option<String>, String) {
    (k.map(String::from), c.to_string())
}
fn after(language: SyntaxLanguage, lines: &[String]) -> Vec<SyntaxDefinition> {
    defs(language, &format!("{}\n", lines.join("\n")))
}
fn sides(after: &[SyntaxDefinition]) -> SideDefinitions<'_> {
    SideDefinitions {
        after: Some(after),
        before: None,
    }
}
fn parts_of(
    hunks: &[GapHunk],
    gaps: &[DiffGap],
    reveals: &GapReveals,
    lines: Option<&[String]>,
) -> Vec<GapPart> {
    revealed_parts(hunks, gaps, reveals, lines, SMALL_GAP)
}

const TS: &str = r#"import x from 'y';
export function resolvePaths(a: string): string[] {
  const out = [a];
  return out;
}
export const add = (a: number, b: number) =>
  a + b;
export class StoreBridge<T> extends Base {
  private count = 0;
  save(value: T): void {
    const next = () => {
      this.count++;
    };
    next();
  }
  handler = () => {
    return 1;
  };
}
interface Shape {
  area(): number;
  name: string;
}
enum Color { Red, Green }
namespace Tools { export function inner() { return 1; } }
describe('parser', () => {
  beforeEach(() => {});
  it('parses paths', () => {
    expect(1).toBe(1);
  });
  test.only(`template`, async () => {
    await 1;
  });
});
"#;
const RUST: &str = r#"use std::fmt;
pub struct Store {
    a: u32,
}
impl Store {
    pub const LIMIT: u32 = 3;
    pub fn new() -> Self {
        Store { a: 0 }
    }
}
impl fmt::Display for Store {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        Ok(())
    }
}
pub trait Bridge {
    fn send(&self);
    fn flush(&self) {
        self.send();
    }
}
pub enum Event {
    Saved,
}
fn top() {
    let x = 1;
}
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn creates_store() {
        assert_eq!(1, 1);
    }
}
"#;
fn ts() -> Vec<&'static str> {
    TS.split('\n').collect()
}
fn rust() -> Vec<&'static str> {
    RUST.split('\n').collect()
}

#[test]
fn every_grammar_loads() {
    for language in SYNTAX_LANGUAGES {
        assert!(definitions(language, "").is_some(), "{}", language.as_str());
    }
}

#[test]
fn tag_queries_are_the_donors() {
    // From the donor's src/assets/tree-sitter/manifest.json.
    for (name, sha) in [
        (
            "typescript",
            "b391288bcc71b513a5df7c9bb232d8bc7418d7e274b125aa0aa4bdd6121a0338",
        ),
        (
            "javascript",
            "6ef988cce5a428a15b5460e3ee96f1478705f965fc6e848a91a18bfa6c6f0212",
        ),
        (
            "rust",
            "f22867fdebde5cb091861c08d34690dc2540f4318068bf81be9f6b0d348ab8c1",
        ),
        (
            "go",
            "d1a9b1f678fe0278b85054e2dc56a28ef26aa478b8c88fb2b0dd83cdcdb9db35",
        ),
        (
            "python",
            "d0f3e577878167bfabc30e526e497bce58d1699b9bcabf8ab3a50698efb5ca3e",
        ),
        (
            "java",
            "bcb22147b8582d92743fc973864cefb894a4c12b3957f16f3d472b2ec7cd4c49",
        ),
        (
            "csharp",
            "4ed08da0162ecd48206ac34bebe7ea9757a8c7b617f6ad8f70c168d685d514fe",
        ),
    ] {
        let digest = Sha256::digest(tags(name).as_bytes());
        let hex: String = digest.iter().map(|b| format!("{b:02x}")).collect();
        assert_eq!(hex, sha, "{name}-tags.scm");
    }
}

#[test]
fn typescript_scopes_functions_arrow_consts_classes_methods_nested_and_test_calls() {
    let ts = ts();
    let list = defs(SyntaxLanguage::Typescript, TS);
    assert_eq!(
        label_at(&list, line_of(&ts, "  const out = [a];")).as_deref(),
        Some("resolvePaths()")
    );
    assert_eq!(
        label_at(&list, line_of(&ts, "  a + b;")).as_deref(),
        Some("add()")
    );
    // A const arrow function covers its `export const` line.
    let add: Vec<_> = list
        .iter()
        .filter(|d| d.label == "add()")
        .map(|d| (d.start, d.end, d.kind))
        .collect();
    assert_eq!(
        add,
        [(
            line_of(&ts, "export const add = (a: number, b: number) =>"),
            line_of(&ts, "  a + b;"),
            DefinitionKind::Function
        )]
    );
    assert_eq!(
        label_at(&list, line_of(&ts, "  private count = 0;")).as_deref(),
        Some("class StoreBridge")
    );
    assert_eq!(
        label_at(&list, line_of(&ts, "    next();")).as_deref(),
        Some("StoreBridge.save()")
    );
    // A const arrow function nested in a method is the smallest definition around its body.
    assert_eq!(
        label_at(&list, line_of(&ts, "      this.count++;")).as_deref(),
        Some("next()")
    );
    assert_eq!(
        label_at(&list, line_of(&ts, "    return 1;")).as_deref(),
        Some("StoreBridge.handler()")
    );
    assert_eq!(
        label_at(&list, line_of(&ts, "  name: string;")).as_deref(),
        Some("interface Shape")
    );
    assert_eq!(
        label_at(&list, line_of(&ts, "    expect(1).toBe(1);")).as_deref(),
        Some("it(\"parses paths\")")
    );
    assert_eq!(
        label_at(&list, line_of(&ts, "  beforeEach(() => {});")).as_deref(),
        Some("describe(\"parser\")")
    );
    assert_eq!(
        label_at(&list, line_of(&ts, "    await 1;")).as_deref(),
        Some("test.only(\"template\")")
    );
    assert_eq!(
        label_at(&list, line_of(&ts, "import x from 'y';")),
        None,
        "Top-level lines have no scope"
    );
    let kind = |label: &str| list.iter().rfind(|d| d.label == label).map(|d| d.kind);
    assert_eq!(kind("enum Color"), Some(DefinitionKind::Enum));
    assert_eq!(kind("namespace Tools"), Some(DefinitionKind::Module));
    assert_eq!(kind("it(\"parses paths\")"), Some(DefinitionKind::Test));
    // The signature ends where the body opens.
    let save = list
        .iter()
        .find(|d| d.label == "StoreBridge.save()")
        .unwrap();
    let at = line_of(&ts, "  save(value: T): void {");
    assert_eq!((save.start, save.signature_end), (at, at));
}

#[test]
fn tsx_and_javascript_use_the_same_patterns() {
    let tsx = defs(
        SyntaxLanguage::Tsx,
        "export function Panel() {\n  return <div>{1}</div>;\n}\n",
    );
    assert_eq!(label_at(&tsx, 2).as_deref(), Some("Panel()"));
    let js = defs(
        SyntaxLanguage::Javascript,
        "class A {\n  run() {\n    return 1;\n  }\n  field = () => {\n    return 2;\n  };\n}\nit('works', () => {\n  run();\n});\n",
    );
    assert_eq!(label_at(&js, 3).as_deref(), Some("A.run()"));
    assert_eq!(label_at(&js, 6).as_deref(), Some("A.field()"));
    assert_eq!(label_at(&js, 10).as_deref(), Some("it(\"works\")"));
}

#[test]
fn rust_scopes_functions_impl_blocks_and_their_methods_traits_and_test_functions() {
    let rust = rust();
    let list = defs(SyntaxLanguage::Rust, RUST);
    let at = |t: &str| label_at(&list, line_of(&rust, t));
    assert_eq!(at("        Store { a: 0 }").as_deref(), Some("Store.new()"));
    assert_eq!(
        at("    pub const LIMIT: u32 = 3;").as_deref(),
        Some("impl Store")
    );
    assert_eq!(at("        Ok(())").as_deref(), Some("Store.fmt()"));
    let display = list
        .iter()
        .find(|d| d.kind == DefinitionKind::Impl && d.label.contains("Display"));
    assert_eq!(
        display.map(|d| d.label.as_str()),
        Some("impl fmt::Display for Store")
    );
    assert_eq!(at("    fn send(&self);").as_deref(), Some("trait Bridge"));
    assert_eq!(
        at("        self.send();").as_deref(),
        Some("Bridge.flush()")
    );
    assert_eq!(at("    a: u32,").as_deref(), Some("struct Store"));
    assert_eq!(at("    Saved,").as_deref(), Some("enum Event"));
    assert_eq!(at("    let x = 1;").as_deref(), Some("top()"));
    assert_eq!(
        at("        assert_eq!(1, 1);").as_deref(),
        Some("test creates_store()")
    );
    // The attribute is part of the test function, and the module's attribute part of the module.
    let test_fn = list
        .iter()
        .find(|d| d.kind == DefinitionKind::Test)
        .unwrap();
    assert_eq!(test_fn.start, line_of(&rust, "    #[test]"));
    assert_eq!(
        test_fn.signature_end,
        line_of(&rust, "    fn creates_store() {")
    );
    assert_eq!(
        list.iter()
            .find(|d| d.label == "mod tests")
            .map(|d| d.start),
        Some(line_of(&rust, "#[cfg(test)]"))
    );
    assert_eq!(at("    use super::*;").as_deref(), Some("mod tests"));
}

#[test]
fn go_python_java_json_and_yaml_find_their_definitions() {
    let go = defs(
        SyntaxLanguage::Go,
        "package x\n\ntype Store struct {\n\ta int\n}\n\nfunc (s *Store) Save() {\n\ts.a++\n}\n\nfunc TestSave(t *testing.T) {\n\tt.Log()\n}\n",
    );
    assert_eq!(
        [label_at(&go, 4), label_at(&go, 8), label_at(&go, 12)],
        [
            Some("struct Store".into()),
            Some("Store.Save()".into()),
            Some("test TestSave()".into())
        ]
    );
    let python = defs(
        SyntaxLanguage::Python,
        "class Store:\n    @property\n    def size(self):\n        return 1\n\ndef test_size():\n    assert Store().size == 1\n",
    );
    assert_eq!(
        [label_at(&python, 4), label_at(&python, 7)],
        [Some("Store.size()".into()), Some("test test_size()".into())]
    );
    assert_eq!(
        python
            .iter()
            .find(|d| d.label == "Store.size()")
            .map(|d| d.start),
        Some(2),
        "Decorators belong to the definition"
    );
    let java = defs(
        SyntaxLanguage::Java,
        "class Store {\n  void save() {\n    count++;\n  }\n}\n",
    );
    assert_eq!(label_at(&java, 3).as_deref(), Some("Store.save()"));
    let json = defs(
        SyntaxLanguage::Json,
        "{\n  \"scripts\": {\n    \"test\": \"x\"\n  }\n}\n",
    );
    assert_eq!(label_at(&json, 3).as_deref(), Some("\"scripts\""));
    let yaml = defs(
        SyntaxLanguage::Yaml,
        "jobs:\n  build:\n    runs-on: x\n    steps: []\n",
    );
    assert_eq!(label_at(&yaml, 4).as_deref(), Some("build:"));
}

const UNITY: &str = r#"using UnityEngine;

namespace Klang.Seed.World
{
    [RequireComponent(typeof(Rigidbody))]
    public class Navmesh : MonoBehaviour
    {
        [SerializeField] private float speed = 2f;

        public float Height
        {
            get { return transform.position.y; }
        }

        public Navmesh()
        {
            speed = 1f;
        }

        private void Update()
        {
            float Step(float s)
            {
                return s * Time.deltaTime;
            }
            transform.Translate(0, Step(speed), 0);
        }

        public struct Cell
        {
            public int X;
        }

        public record struct Edge(int From, int To);

        public enum Layer
        {
            Ground,
            Water,
        }
    }

    public interface IWalkable
    {
        bool CanWalk(Vector3 at);
    }
}
"#;
const FILE_SCOPED: &str = r#"namespace Klang.Seed.Tests;

public class NavmeshTests
{
    [Test]
    public void FindsAPath()
    {
        Assert.IsTrue(true);
    }

    [UnityTest]
    public IEnumerator Settles()
    {
        yield return null;
    }
}
"#;

#[test]
fn csharp_scopes_namespaces_classes_structs_records_enums_members_and_unity_tests() {
    let unity: Vec<&str> = UNITY.split('\n').collect();
    let list = defs(SyntaxLanguage::Csharp, UNITY);
    let at = |t: &str| line_of(&unity, t);
    let scope = |t: &str| label_at(&list, at(t));
    assert_eq!(
        scope("            get { return transform.position.y; }").as_deref(),
        Some("Navmesh.Height")
    );
    assert_eq!(
        scope("            speed = 1f;").as_deref(),
        Some("Navmesh.Navmesh()")
    );
    assert_eq!(
        scope("            transform.Translate(0, Step(speed), 0);").as_deref(),
        Some("Navmesh.Update()")
    );
    assert_eq!(
        scope("                return s * Time.deltaTime;").as_deref(),
        Some("Step()")
    );
    assert_eq!(
        scope("            public int X;").as_deref(),
        Some("struct Cell")
    );
    assert_eq!(scope("            Water,").as_deref(), Some("enum Layer"));
    assert_eq!(
        list.iter()
            .find(|d| d.name == "CanWalk")
            .map(|d| d.label.as_str()),
        Some("IWalkable.CanWalk()")
    );
    assert_eq!(
        scope("        [SerializeField] private float speed = 2f;").as_deref(),
        Some("class Navmesh")
    );
    // The attribute belongs to the class.
    assert_eq!(
        list.iter()
            .find(|d| d.label == "class Navmesh")
            .map(|d| d.start),
        Some(at("    [RequireComponent(typeof(Rigidbody))]"))
    );
    assert_eq!(
        chain_of(
            &list,
            at("            transform.Translate(0, Step(speed), 0);")
        ),
        ["namespace Klang.Seed.World", "class Navmesh", "Update()"]
    );
    assert_eq!(
        list.iter()
            .find(|d| d.name == "Edge")
            .map(|d| d.crumb.as_str()),
        Some("record struct Edge")
    );
    assert_eq!(
        chain_of(
            &list,
            at("            get { return transform.position.y; }")
        )
        .last()
        .map(String::as_str),
        Some("Height")
    );

    let tests: Vec<&str> = FILE_SCOPED.split('\n').collect();
    let scoped = defs(SyntaxLanguage::Csharp, FILE_SCOPED);
    assert_eq!(
        label_at(&scoped, line_of(&tests, "        Assert.IsTrue(true);")).as_deref(),
        Some("test FindsAPath()")
    );
    assert_eq!(
        label_at(&scoped, line_of(&tests, "        yield return null;")).as_deref(),
        Some("test Settles()")
    );
    assert_eq!(
        chain_of(&scoped, line_of(&tests, "        yield return null;")),
        [
            "namespace Klang.Seed.Tests",
            "class NavmeshTests",
            "Settles()"
        ]
    );
    assert_eq!(
        syntax_language("Assets/Scripts/Navmesh.cs"),
        Some(SyntaxLanguage::Csharp)
    );
}

#[test]
fn breadcrumbs_in_rust_mod_impl_fn_and_impl_trait_for_t() {
    let source = r#"mod api {
    pub struct GameplayClient;
    impl GameplayClient {
        pub fn list_badge_grants(&self) -> u32 {
            let grants = 1;
            grants
        }
    }
    impl fmt::Display for GameplayClient {
        fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
            Ok(())
        }
    }
    pub trait Bridge {
        fn send(&self);
    }
    macro_rules! twice {
        ($e:expr) => { $e * 2 };
    }
}
"#;
    let lines: Vec<&str> = source.split('\n').collect();
    let list = defs(SyntaxLanguage::Rust, source);
    assert_eq!(
        chain_of(&list, line_of(&lines, "            let grants = 1;")),
        ["mod api", "impl GameplayClient", "fn list_badge_grants"]
    );
    assert_eq!(
        chain_of(&list, line_of(&lines, "            Ok(())")),
        ["mod api", "impl fmt::Display for GameplayClient", "fn fmt"]
    );
    assert_eq!(
        chain_of(&list, line_of(&lines, "        fn send(&self);")),
        ["mod api", "trait Bridge"]
    );
    assert_eq!(
        chain_of(&list, line_of(&lines, "        ($e:expr) => { $e * 2 };")),
        ["mod api", "macro_rules! twice"]
    );
    // The #[test] function of the fixture above is an `fn` crumb inside its module.
    let rust = rust();
    let fixture = defs(SyntaxLanguage::Rust, RUST);
    assert_eq!(
        chain_of(&fixture, line_of(&rust, "        assert_eq!(1, 1);")),
        ["mod tests", "fn creates_store"]
    );
    assert_eq!(
        chain_of(&fixture, line_of(&rust, "    let x = 1;")),
        ["fn top"]
    );
    // The browser suite's lazy handlers.
    let (_, handler_after) = lazy_handler(3);
    let handler = after(SyntaxLanguage::Rust, &handler_after);
    assert_eq!(
        chain_of(
            &handler,
            line_of_s(&handler_after, "            total += 30 * 2;")
        ),
        ["mod api", "impl Client3", "fn handler_3"]
    );
}

#[test]
fn breadcrumbs_in_typescript_class_method_nested_arrow_consts_describe_it() {
    let ts = ts();
    let list = defs(SyntaxLanguage::Typescript, TS);
    assert_eq!(
        chain_of(&list, line_of(&ts, "      this.count++;")),
        ["class StoreBridge", "save()", "next()"]
    );
    assert_eq!(
        chain_of(&list, line_of(&ts, "    return 1;")),
        ["class StoreBridge", "handler()"]
    );
    assert_eq!(
        chain_of(&list, line_of(&ts, "  const out = [a];")),
        ["function resolvePaths()"]
    );
    assert_eq!(chain_of(&list, line_of(&ts, "  a + b;")), ["add()"]);
    assert_eq!(
        chain_of(&list, line_of(&ts, "    expect(1).toBe(1);")),
        ["describe \"parser\"", "it \"parses paths\""]
    );
    assert_eq!(
        chain_of(&list, line_of(&ts, "    await 1;")),
        ["describe \"parser\"", "test.only \"template\""]
    );
    assert_eq!(
        chain_of(&list, line_of(&ts, "  name: string;")),
        ["interface Shape"]
    );
    let nested = defs(
        SyntaxLanguage::Typescript,
        "namespace Tools {\n  export class Panel {\n    open() {\n      const step = () => {\n        return 1;\n      };\n    }\n  }\n}\n",
    );
    assert_eq!(
        chain_of(&nested, 5),
        ["namespace Tools", "class Panel", "open()", "step()"]
    );
}

#[test]
fn breadcrumbs_in_go_and_python() {
    let go = defs(
        SyntaxLanguage::Go,
        "package x\n\ntype Store struct {\n\ta int\n}\n\nfunc (s *Store) Save() {\n\ts.a++\n}\n\nfunc Load() {\n\treturn\n}\n",
    );
    assert_eq!(chain_of(&go, 8), ["func (s *Store) Save"]);
    assert_eq!(chain_of(&go, 12), ["func Load"]);
    assert_eq!(chain_of(&go, 4), ["type Store"]);
    let python = defs(
        SyntaxLanguage::Python,
        "class Store:\n    @property\n    def size(self):\n        def inner():\n            return 1\n        return inner()\n",
    );
    assert_eq!(
        chain_of(&python, 5),
        ["class Store", "def size", "def inner"]
    );
    assert_eq!(chain_of(&python, 6), ["class Store", "def size"]);
}

#[test]
fn a_pinned_header_names_the_definitions_around_one_line_on_either_side() {
    let list = defs(
        SyntaxLanguage::Typescript,
        "export function alpha() {\n  let a = 1;\n}\nconst top = 1;\nexport class Box {\n  open() {\n    return 1;\n  }\n}\n",
    );
    let at = |line: i64| {
        chain_at(sides(&list), Side::After, line)
            .map(|c| c.into_iter().map(|d| d.crumb).collect::<Vec<_>>())
    };
    assert_eq!(at(2), Some(vec!["function alpha()".into()]));
    assert_eq!(
        at(1),
        Some(vec!["function alpha()".into()]),
        "The signature line is inside"
    );
    assert_eq!(at(4), Some(vec![]), "Outside every definition");
    assert_eq!(at(7), Some(vec!["class Box".into(), "open()".into()]));
    assert_eq!(
        chain_at(sides(&list), Side::Before, 2),
        None,
        "No old definitions, no answer"
    );
    let both = SideDefinitions {
        after: Some(&[]),
        before: Some(&list),
    };
    assert_eq!(
        chain_at(both, Side::Before, 2).map(|c| c.into_iter().map(|d| d.crumb).collect::<Vec<_>>()),
        Some(vec!["function alpha()".into()])
    );
}

#[test]
fn a_crumb_names_its_kind_word_apart_for_the_keyword_tint_a_crumb_without_one_has_none() {
    let rust = defs(
        SyntaxLanguage::Rust,
        "mod api {\n    impl Store {\n        fn save(&self) {\n            let a = 1;\n        }\n    }\n}\n",
    );
    assert_eq!(
        keywords_of(&rust, 4),
        [
            kw(Some("mod"), "mod api"),
            kw(Some("impl"), "impl Store"),
            kw(Some("fn"), "fn save")
        ]
    );
    let go = defs(
        SyntaxLanguage::Go,
        "package x\n\nfunc (s *Store) Save() {\n\ts.a++\n}\n",
    );
    assert_eq!(
        keywords_of(&go, 4),
        [kw(Some("func"), "func (s *Store) Save")]
    );
    let python = defs(
        SyntaxLanguage::Python,
        "class Store:\n    def size(self):\n        return 1\n",
    );
    assert_eq!(
        keywords_of(&python, 3),
        [
            kw(Some("class"), "class Store"),
            kw(Some("def"), "def size")
        ]
    );
    let ts = ts();
    let list = defs(SyntaxLanguage::Typescript, TS);
    assert_eq!(
        keywords_of(&list, line_of(&ts, "      this.count++;")),
        [
            kw(Some("class"), "class StoreBridge"),
            kw(None, "save()"),
            kw(None, "next()")
        ]
    );
    assert_eq!(
        keywords_of(&list, line_of(&ts, "  const out = [a];")),
        [kw(Some("function"), "function resolvePaths()")]
    );
    assert_eq!(
        keywords_of(&list, line_of(&ts, "    expect(1).toBe(1);")),
        [
            kw(None, "describe \"parser\""),
            kw(None, "it \"parses paths\"")
        ]
    );
    let unity = defs(SyntaxLanguage::Csharp, UNITY);
    let lines: Vec<&str> = UNITY.split('\n').collect();
    assert_eq!(
        keywords_of(
            &unity,
            line_of(
                &lines,
                "            transform.Translate(0, Step(speed), 0);"
            )
        ),
        [
            kw(Some("namespace"), "namespace Klang.Seed.World"),
            kw(Some("class"), "class Navmesh"),
            kw(None, "Update()")
        ]
    );
    assert_eq!(
        unity
            .iter()
            .find(|d| d.name == "Edge")
            .and_then(|d| d.crumb_keyword.as_deref()),
        Some("record struct")
    );
}

fn def_at(kind: DefinitionKind, name: &str, crumb: &str, start: i64, end: i64) -> SyntaxDefinition {
    SyntaxDefinition {
        kind,
        name: name.into(),
        label: crumb.into(),
        crumb: crumb.into(),
        crumb_keyword: None,
        start,
        end,
        signature_end: start,
    }
}

#[test]
fn a_long_breadcrumb_keeps_the_innermost_two_crumbs_the_whole_chain_is_its_label() {
    use DefinitionKind::*;
    let list = vec![
        def_at(Module, "api", "mod api", 1, 100),
        def_at(Module, "v2", "mod v2", 2, 90),
        def_at(Impl, "GameplayClient", "impl GameplayClient", 3, 80),
        def_at(Method, "list_badge_grants", "fn list_badge_grants", 10, 20),
        // The same lines as the impl add nothing.
        def_at(Impl, "GameplayClient", "impl GameplayClient", 3, 80),
    ];
    let chain = definition_chain(&list, &list[3]);
    assert_eq!(
        chain.iter().map(|d| d.crumb.as_str()).collect::<Vec<_>>(),
        [
            "mod api",
            "mod v2",
            "impl GameplayClient",
            "fn list_badge_grants"
        ]
    );
    let crumbs: Vec<ScopeCrumb> = chain
        .into_iter()
        .map(|definition| ScopeCrumb {
            definition,
            reveal: None,
            provisional: false,
        })
        .collect();
    assert_eq!(
        spoken_chain("build_api_routes.rs", &crumbs[2..]),
        "In build_api_routes.rs, impl GameplayClient, function list_badge_grants"
    );
    // A pinned crumb is a button that names where it goes (#417).
    assert_eq!(jump_label(&list[2]), "Go to impl GameplayClient");
    assert_eq!(jump_label(&list[3]), "Go to function list_badge_grants");
    assert_eq!(
        jump_label(&def_at(
            Class,
            "ProductionProcessRunner",
            "class ProductionProcessRunner",
            1,
            9
        )),
        "Go to class ProductionProcessRunner"
    );
}

#[test]
fn tag_queries_keep_only_their_definition_patterns() {
    let source = "; a comment (with parens)\n(call_expression function: (identifier) @name) @reference.call\n\n(function_item name: (identifier) @name) @definition.function\n(a (#match? @x \"^(\\\\)\\\")$\")) @definition.class\n";
    assert_eq!(
        definition_patterns(source),
        "(function_item name: (identifier) @name) @definition.function\n\n(a (#match? @x \"^(\\\\)\\\")$\")) @definition.class"
    );
}

#[test]
fn unsupported_languages_and_broken_source_fall_back() {
    assert_eq!(syntax_language("lib/notes.rb"), None);
    assert_eq!(syntax_language("Makefile"), None);
    assert_eq!(
        syntax_language("src/a.d.ts"),
        Some(SyntaxLanguage::Typescript)
    );
    assert_eq!(syntax_language("src/App.TSX"), Some(SyntaxLanguage::Tsx));
    assert_eq!(syntax_language("Cargo.lock"), None);
    // Tree-sitter recovers from syntax errors: the definitions it can still see remain.
    let broken = defs(
        SyntaxLanguage::Typescript,
        "function ok() {\n  return 1;\n}\nfunction broken( {\n",
    );
    assert_eq!(label_at(&broken, 2).as_deref(), Some("ok()"));
    // A hunk with no new-side definitions has no scope.
    let hunks = vec![GapHunk {
        old_start: 5,
        new_start: 5,
        rows: vec![
            DiffRow {
                kind: RowKind::Del,
                text: "a".into(),
            },
            DiffRow {
                kind: RowKind::Add,
                text: "b".into(),
            },
        ],
        no_eof_old: false,
        no_eof_new: false,
    }];
    let gaps = diff_gaps(&hunks, Some(10)).unwrap();
    let lines: Vec<String> = (0..10).map(|i| i.to_string()).collect();
    let parts = parts_of(&hunks, &gaps, &GapReveals::new(), Some(&lines));
    assert!(hunk_scopes(&parts, Some(&gaps), sides(&[]), &shown_lines(&parts).after).is_empty());
}

#[test]
fn a_definition_the_change_covers_whole_is_the_change_not_its_scope() {
    let list = vec![
        def_at(DefinitionKind::Class, "A", "class A", 1, 30),
        SyntaxDefinition {
            label: "A.m()".into(),
            ..def_at(DefinitionKind::Method, "m", "m()", 10, 14)
        },
    ];
    let label = |d: Option<&SyntaxDefinition>| d.map(|d| d.label.clone());
    assert_eq!(
        label(enclosing_definition(&list, 10, 14)).as_deref(),
        Some("class A")
    );
    assert_eq!(
        label(enclosing_definition(&list, 11, 12)).as_deref(),
        Some("A.m()")
    );
    assert_eq!(
        label(enclosing_definition(&list, 9, 15)).as_deref(),
        Some("class A")
    );
    assert_eq!(enclosing_definition(&list, 31, 31), None);
    // Deleted lines sit between two new lines; their scope holds both.
    assert_eq!(label(enclosing_point(&list, 12)).as_deref(), Some("A.m()"));
    assert_eq!(
        label(enclosing_point(&list, 10)).as_deref(),
        Some("class A")
    );
}

#[test]
fn the_cap_whole_up_to_150_lines_the_signature_beyond() {
    let at = |lines: i64, signature: i64| SyntaxDefinition {
        signature_end: 99 + signature,
        ..def_at(DefinitionKind::Function, "f", "f()", 100, 99 + lines)
    };
    let reveal = |d: SyntaxDefinition| {
        let r = definition_reveal(&d, WHOLE_DEFINITION_LINES);
        (r.kind, r.start, r.end)
    };
    assert_eq!(
        reveal(at(WHOLE_DEFINITION_LINES, 1)),
        (RevealKind::Whole, 100, 249)
    );
    assert_eq!(
        reveal(at(WHOLE_DEFINITION_LINES + 1, 1)),
        (RevealKind::Signature, 100, 100)
    );
    assert_eq!(reveal(at(400, 3)), (RevealKind::Signature, 100, 102));
    // A signature longer than ten lines shows its first ten.
    assert_eq!(reveal(at(400, 30)), (RevealKind::Signature, 100, 109));
}

fn labels(scopes: &HunkScopes) -> Vec<String> {
    scopes
        .iter()
        .map(|(_, s)| s.definition.label.clone())
        .collect()
}
fn crumbs(scopes: &HunkScopes) -> Vec<Vec<String>> {
    scopes
        .iter()
        .map(|(_, s)| s.chain.iter().map(|c| c.definition.crumb.clone()).collect())
        .collect()
}
fn by_key<'a>(scopes: &'a HunkScopes, key: &str) -> &'a HunkScope {
    scope_of(scopes, key).unwrap_or_else(|| panic!("{key}"))
}

#[test]
fn hunk_scopes_in_a_typescript_file_show_scope_show_whole_function_and_the_signature_past_the_cap()
{
    let (before, after_lines) = (scope_before(), scope_after());
    let after_defs = after(SyntaxLanguage::Typescript, &after_lines);
    let hunks = hunks_of(&before, &after_lines);
    assert_eq!(hunks.len(), 4);
    let gaps = diff_gaps(&hunks, Some(after_lines.len() as i64)).unwrap();
    let mut reveals = GapReveals::new();
    let mut parts = parts_of(&hunks, &gaps, &reveals, Some(&after_lines));
    let mut scopes = hunk_scopes(
        &parts,
        Some(&gaps),
        sides(&after_defs),
        &shown_lines(&parts).after,
    );
    assert_eq!(
        labels(&scopes),
        [
            "resolvePaths()",
            "StoreBridge.flush()",
            "migrate()",
            "it(\"joins names\")"
        ]
    );
    // Show scope: resolvePaths costs a line above and one below; the 63-line flush() and the 205-line migrate() cost
    // far more; the test already shows whole.
    let plan = show_scope_plan(
        &parts,
        Some(&gaps),
        sides(&after_defs),
        SCOPE_CONTEXT_BUDGET,
        SCOPE_JOIN_LINES,
    );
    assert_eq!(
        plan.iter()
            .map(|s| (s.definition.label.clone(), s.spans.clone()))
            .collect::<Vec<_>>(),
        [("resolvePaths()".to_string(), vec![(4, 4), (12, 12)])]
    );
    let h1 = by_key(&scopes, "h1");
    assert_eq!(
        reveal_label(&h1.definition, h1.reveal),
        "Show whole function"
    );
    assert_eq!(
        crumbs(&scopes),
        [
            vec!["function resolvePaths()"],
            vec!["class StoreBridge", "flush()"],
            vec!["function migrate()"],
            vec!["describe \"resolvePaths\"", "it \"joins names\""]
        ]
    );
    let h2 = by_key(&scopes, "h2");
    assert_eq!(h2.reveal.map(|r| r.kind), Some(RevealKind::Signature));
    assert_eq!(
        reveal_label(&h2.definition, h2.reveal),
        "Show function signature"
    );
    // Showing them reveals each definition and nothing else.
    for scope in &plan {
        for &(start, end) in &scope.spans {
            reveals = reveal_span(&reveals, &gaps, start, end);
        }
    }
    parts = parts_of(&hunks, &gaps, &reveals, Some(&after_lines));
    let mut shown = shown_lines(&parts).after;
    let resolve = by_key(&scopes, "h0").definition.clone();
    for line in resolve.start..=resolve.end {
        assert!(shown.contains_key(&line), "resolvePaths line {line} shows");
    }
    assert!(
        !shown.contains_key(&(resolve.start - 1)),
        "The line above resolvePaths stays hidden"
    );
    scopes = hunk_scopes(&parts, Some(&gaps), sides(&after_defs), &shown);
    assert_eq!(by_key(&scopes, "h0").reveal, None, "Nothing left to show");
    // Show whole function on the method.
    let flush = by_key(&scopes, "h1").clone();
    let flush_reveal = flush.reveal.unwrap();
    reveals = reveal_span(&reveals, &gaps, flush_reveal.start, flush_reveal.end);
    parts = parts_of(&hunks, &gaps, &reveals, Some(&after_lines));
    shown = shown_lines(&parts).after;
    for line in flush.definition.start..=flush.definition.end {
        assert!(shown.contains_key(&line));
    }
    assert!(
        !shown.contains_key(&(flush.definition.start - 1))
            && !shown.contains_key(&(flush.definition.end + 1))
    );
    // Past the cap: the signature shows above the hunk, and the lines between stay hidden.
    let migrate = by_key(&scopes, "h2").clone();
    let migrate_reveal = migrate.reveal.unwrap();
    let (pin, pinned_reveals) = pin_lines(
        &hunks,
        &gaps,
        &reveals,
        migrate_reveal.start,
        migrate_reveal.end,
    );
    assert_eq!(
        pin,
        Some((migrate.definition.start, migrate.definition.start))
    );
    let with_pin = with_pins(&hunks, &[pin.unwrap()], &after_lines);
    let pin_gaps = diff_gaps(&with_pin, Some(after_lines.len() as i64)).unwrap();
    parts = parts_of(&with_pin, &pin_gaps, &pinned_reveals, Some(&after_lines));
    shown = shown_lines(&parts).after;
    assert!(
        shown.contains_key(&migrate.definition.start),
        "The signature shows"
    );
    assert!(
        !shown.contains_key(&(migrate.definition.start + 1)),
        "The body above the hunk stays hidden"
    );
    // The earlier reveals moved with their gaps: the method is still whole.
    for line in flush.definition.start..=flush.definition.end {
        assert!(shown.contains_key(&line));
    }
    scopes = hunk_scopes(&parts, Some(&pin_gaps), sides(&after_defs), &shown);
    assert_eq!(
        scopes
            .iter()
            .find(|(_, s)| s.definition.label == "migrate()")
            .map(|(_, s)| s.reveal),
        Some(None)
    );
    assert_eq!(
        scopes.len(),
        4,
        "The pinned signature has no scope of its own"
    );
}

#[test]
fn hunk_scopes_in_a_rust_file_with_deleted_lines_looked_up_in_the_old_tree() {
    let (before_lines, after_lines) = (store_before(), store_after());
    let after_defs = after(SyntaxLanguage::Rust, &after_lines);
    let before_defs = after(SyntaxLanguage::Rust, &before_lines);
    let hunks = hunks_of(&before_lines, &after_lines);
    let gaps = diff_gaps(&hunks, Some(after_lines.len() as i64)).unwrap();
    let parts = parts_of(&hunks, &gaps, &GapReveals::new(), Some(&after_lines));
    let both = SideDefinitions {
        after: Some(&after_defs),
        before: Some(&before_defs),
    };
    let scopes = hunk_scopes(&parts, Some(&gaps), both, &shown_lines(&parts).after);
    assert_eq!(
        scopes
            .iter()
            .map(|(_, s)| (s.definition.label.as_str(), s.side))
            .collect::<Vec<_>>(),
        [
            ("impl StoreBridge", Side::After),
            ("StoreBridge.save()", Side::After),
            ("trait Bridge", Side::After),
            ("cleanup()", Side::Before),
            ("test saves_items()", Side::After),
        ]
    );
    let first = &scopes[0].1;
    assert_eq!(
        reveal_label(&first.definition, first.reveal),
        "Show whole impl block"
    );
    // Each hunk's breadcrumb; the deleted line's comes from the old tree.
    assert_eq!(
        crumbs(&scopes),
        [
            vec!["impl StoreBridge"],
            vec!["impl StoreBridge", "fn save"],
            vec!["trait Bridge"],
            vec!["fn cleanup"],
            vec!["mod tests", "fn saves_items"]
        ]
    );
    // A crumb reveals its own definition: the impl block around save(), whole, as it is under the cap.
    let save = &scopes[1].1;
    assert_eq!(
        save.chain[0].reveal.map(|r| r.kind),
        Some(RevealKind::Whole)
    );
    assert_eq!(
        save.chain[0].reveal.unwrap().start,
        line_of_s(&after_lines, "impl StoreBridge {")
    );
    assert_eq!(
        save.chain.last().unwrap().reveal,
        save.reveal,
        "The innermost crumb is the action"
    );
    // The old definition maps to new lines: cleanup() lost a line.
    let cleanup = &scopes
        .iter()
        .find(|(_, s)| s.definition.label == "cleanup()")
        .unwrap()
        .1
        .definition;
    let at = line_of_s(&after_lines, "pub fn cleanup(store: &mut StoreBridge) {");
    assert_eq!((cleanup.start, cleanup.end), (at, at + 3));
    // Without the old side, a deletion's scope comes from the new tree around where the lines were.
    let after_only = hunk_scopes(
        &parts,
        Some(&gaps),
        sides(&after_defs),
        &shown_lines(&parts).after,
    );
    assert_eq!(after_only[3].1.definition.label, "cleanup()");
    assert_eq!(after_only[3].1.side, Side::After);
    assert_eq!(old_to_new(&parts, &gaps, 1), Some(1));
}

#[test]
fn parsing_a_3000_line_typescript_file_and_a_rust_file() {
    // Build each query first, so the numbers are parse and query time alone.
    defs(SyntaxLanguage::Typescript, "const a = 1;\n");
    defs(SyntaxLanguage::Rust, "fn a() {}\n");
    let rust_large = (0..600)
        .map(|k| {
            format!("impl Item{k} {{\n    pub fn run(&self) -> u32 {{\n        {k}\n    }}\n}}")
        })
        .collect::<Vec<_>>()
        .join("\n");
    for (name, language, source, expected) in [
        (
            "typescript, 3,000 lines",
            SyntaxLanguage::Typescript,
            format!("{}\n", large_after().join("\n")),
            1000,
        ),
        (
            "rust, 3,000 lines",
            SyntaxLanguage::Rust,
            format!("{rust_large}\n"),
            1200,
        ),
    ] {
        let best = (0..5)
            .map(|_| definitions(language, &source).unwrap())
            .min_by(|a, b| (a.parse + a.query).total_cmp(&(b.parse + b.query)))
            .unwrap();
        // Budget 250 ms, logged and not enforced.
        println!(
            "parse and query, {name}: parse {:.1} ms, query {:.1} ms, {} definitions (budget 250 ms)",
            best.parse,
            best.query,
            best.definitions.len()
        );
        assert_eq!(best.definitions.len(), expected, "{name}");
    }
}

#[test]
fn provisional_crumbs_the_hunk_header_text_from_the_patch_until_the_definitions_arrive() {
    assert_eq!(
        hunk_header_text("@@ -1158,7 +1159,11 @@ public void SetChatQuestId(EntityId characterId, QuestId questId) {")
            .as_deref(),
        Some("public void SetChatQuestId(EntityId characterId, QuestId questId)"),
        "The trailing brace goes"
    );
    assert_eq!(
        hunk_header_text("@@ -5 +5 @@   impl   Store\tfor  Bridge   {  ").as_deref(),
        Some("impl Store for Bridge"),
        "Whitespace collapses"
    );
    assert_eq!(
        hunk_header_text("@@ -1,3 +1,4 @@ def load(path):").as_deref(),
        Some("def load(path):")
    );
    assert_eq!(hunk_header_text("@@ -1,3 +1,4 @@"), None, "No text");
    assert_eq!(
        hunk_header_text("@@ -1,3 +1,4 @@   {"),
        None,
        "Only a brace"
    );
    assert_eq!(hunk_header_text(" context line"), None, "Not a header");
    let long = hunk_header_text(&format!("@@ -1 +1 @@ fn {}() {{", "x".repeat(400))).unwrap();
    assert!(
        long.chars().count() == 160 && long.ends_with('…'),
        "Long text is clipped"
    );
    assert_eq!(
        patch_headers(
            "@@ -1,3 +1,3 @@ fn a() {\n a\n-b\n+c\n@@ -9,0 +10,2 @@\n+x\n+y\n@@ -20,2 +21,0 @@ fn b()\n-p\n-q"
        ),
        [
            PatchHeader {
                new_start: 1,
                text: Some("fn a()".into())
            },
            PatchHeader {
                new_start: 10,
                text: None
            },
            // A side with no lines names the line before it.
            PatchHeader {
                new_start: 22,
                text: Some("fn b()".into())
            },
        ]
    );

    // A Rust handler: the hunk inside handler_3 is named by its header before the file is read.
    let (before, after_lines) = lazy_handler(3);
    let patch = patch_of(&before, &after_lines, true);
    assert!(
        regex::Regex::new(r"^@@ -\d+,\d+ \+\d+,\d+ @@ +pub fn handler_3\(&self\) -> u32 \{\n")
            .unwrap()
            .is_match(&patch),
        "{patch}"
    );
    let hunks = hunks_of(&before, &after_lines);
    let parts = parts_of(
        &hunks,
        &diff_gaps(&hunks, None).unwrap(),
        &GapReveals::new(),
        None,
    );
    let scopes = provisional_scopes(&parts, Some(&patch));
    let scope = by_key(&scopes, "h0");
    assert!(scope.provisional);
    assert_eq!(scope.reveal, None, "Nothing reveals from a header");
    assert_eq!(
        scope
            .chain
            .iter()
            .map(|c| (c.definition.crumb.as_str(), c.provisional))
            .collect::<Vec<_>>(),
        [("pub fn handler_3(&self) -> u32", true)]
    );
    assert_eq!(
        spoken_chain("h003.rs", &scope.chain),
        "In h003.rs, pub fn handler_3(&self) -> u32"
    );

    // Imports change at the top, outside every definition: no header text, so the file alone.
    let mut top: Vec<String> = vec!["use std::fmt;".into(), "use std::io;".into(), "".into()];
    top.extend((0..12).map(|i| format!("const A{i}: u32 = {i};")));
    top.extend(
        [
            "",
            "fn run() {",
            "    let a = 1;",
            "    let d = 4;",
            "    let e = 5;",
            "    let b = 2;",
            "    let c = 3;",
            "}",
        ]
        .map(String::from),
    );
    let changed: Vec<String> = top
        .iter()
        .map(|l| match l.as_str() {
            "use std::io;" => "use std::io::Write;".into(),
            "    let b = 2;" => "    let b = 3;".into(),
            _ => l.clone(),
        })
        .collect();
    let two_patch = patch_of(&top, &changed, true);
    let two_hunks = hunks_of(&top, &changed);
    let two_gaps = diff_gaps(&two_hunks, None).unwrap();
    let two_parts = parts_of(&two_hunks, &two_gaps, &GapReveals::new(), None);
    let two = provisional_scopes(&two_parts, Some(&two_patch));
    assert_eq!(crumbs(&two), [vec![], vec!["fn run()"]]);
    // Real definitions are a separate list: the view shows them instead once they arrive.
    let real_defs = after(SyntaxLanguage::Rust, &changed);
    let real = hunk_scopes(
        &two_parts,
        Some(&two_gaps),
        sides(&real_defs),
        &shown_lines(&two_parts).after,
    );
    assert!(real.iter().all(|(_, s)| !s.provisional));
    assert!(
        provisional_scopes(&two_parts, None).is_empty(),
        "No patch, no provisional crumbs"
    );
}
