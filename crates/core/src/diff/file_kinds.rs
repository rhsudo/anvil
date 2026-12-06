//! Ported from the donor's `lib/file-kinds.ts`: path signals for generated and test files.
//!
//! Only `pathFileKinds` is ported, which tells code intelligence to skip generated files. Not ported here: header
//! evidence (`generatedHeader`), `.gitattributes`, per-repository overrides, extension filters and the
//! classification service → with the Changes tab's file filters (not yet in a group; see `docs/parity.md`).

use std::sync::OnceLock;

use regex::Regex;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FileKindEvidence {
    pub value: bool,
    pub reason: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FileKinds {
    pub generated: FileKindEvidence,
    pub test: FileKindEvidence,
}

const GENERATED_NAMES: &[&str] = &[
    "package-lock.json",
    "npm-shrinkwrap.json",
    "yarn.lock",
    "pnpm-lock.yaml",
    "bun.lock",
    "bun.lockb",
    "cargo.lock",
    "go.sum",
    "composer.lock",
    "gemfile.lock",
    "poetry.lock",
    "uv.lock",
    "pipfile.lock",
    "pdm.lock",
    "packages.lock.json",
    "pubspec.lock",
];

fn re(cell: &'static OnceLock<Regex>, pattern: &str) -> &'static Regex {
    cell.get_or_init(|| Regex::new(pattern).unwrap())
}

const NO_GENERATED: &str = "No generated-file signal";
const NO_TEST: &str = "No test-file signal";

/// Shared conservative path signals; callers choose their own filtering defaults.
pub fn path_file_kinds(path: &str) -> FileKinds {
    static GENERATED_NAME: OnceLock<Regex> = OnceLock::new();
    static PB2: OnceLock<Regex> = OnceLock::new();
    static TEST_DIR: OnceLock<Regex> = OnceLock::new();
    static CONFIG: OnceLock<Regex> = OnceLock::new();
    static ANY_CONFIG: OnceLock<Regex> = OnceLock::new();
    static EXAMPLES: OnceLock<Regex> = OnceLock::new();
    static TEST_NAME: OnceLock<Regex> = OnceLock::new();
    static PY_TEST: OnceLock<Regex> = OnceLock::new();
    static SUFFIX_TEST: OnceLock<Regex> = OnceLock::new();
    let parts: Vec<&str> = path.split('/').collect();
    let name = *parts.last().unwrap_or(&"");
    let dirs = &parts[..parts.len().saturating_sub(1)];
    let lower = name.to_lowercase();
    let generated = if GENERATED_NAMES.contains(&lower.as_str()) {
        format!("Known lockfile: {name}")
    } else if re(
        &GENERATED_NAME,
        r"(?i)\.(?:min\.(?:js|css)|(?:js|css)\.map|generated\.[^.]+|g\.dart|freezed\.dart|pb\.go|pb\.h|pb\.cc|pb\.c|pbf\.go)$",
    )
    .is_match(name)
        || re(&PB2, r"_pb2(?:_grpc)?\.py$").is_match(name)
    {
        "Generated filename convention".into()
    } else if lower.ends_with(".snap") {
        "Generated test snapshot".into()
    } else if dirs
        .iter()
        .any(|p| matches!(p.to_lowercase().as_str(), "__generated__" | "generated"))
    {
        "Inside a generated-code directory".into()
    } else {
        NO_GENERATED.into()
    };
    let directory = dirs.iter().find(|p| {
        re(
            &TEST_DIR,
            r"(?i)^(?:tests?|__tests__|__snapshots__|testdata|e2e|specs?)$",
        )
        .is_match(p)
    });
    let config = re(
        &CONFIG,
        r"^(?:(?:jest|vitest|playwright|cypress|karma|pytest|tox|conftest)\.config\.[^.]+|conftest\.py|pytest\.ini|tox\.ini)$",
    )
    .is_match(&lower)
        || re(&ANY_CONFIG, r"\.config\.[^.]+$").is_match(&lower);
    let example_or_benchmark = dirs
        .iter()
        .any(|p| re(&EXAMPLES, r"(?i)^(?:examples?|benchmarks?|benches)$").is_match(p));
    let test = match directory {
        Some(d) if !config && !example_or_benchmark => format!("Inside {d}/"),
        _ if !config
            && !example_or_benchmark
            && (re(&TEST_NAME, r"(?i)\.(?:test|spec)\.[^.]+$").is_match(name)
                || re(&PY_TEST, r"(?i)^test_.+\.py$").is_match(name)
                || re(
                    &SUFFIX_TEST,
                    r"(?:_test\.(?:go|rs|py|rb)|_spec\.rb|(?:Test|Tests|Spec)\.(?:java|kt|scala|cs|swift))$",
                )
                .is_match(name)) =>
        {
            "Test filename convention".into()
        }
        _ => NO_TEST.into(),
    };
    FileKinds {
        generated: FileKindEvidence {
            value: generated != NO_GENERATED,
            reason: generated,
        },
        test: FileKindEvidence {
            value: test != NO_TEST,
            reason: test,
        },
    }
}
