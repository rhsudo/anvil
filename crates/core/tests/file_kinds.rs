//! Ported from the donor's `tests/file-kinds.test.ts`: 1 of its 14 cases, the path signals code intelligence uses
//! (line 29).
//!
//! Dropped → with the Changes tab's file filters (not yet in a group; `docs/parity.md`): the snapshot and override
//! case (67), header evidence (80, 171), `.gitattributes` (87, 364), saved preferences and overrides (103, 194, 342),
//! the classification service (128, 226, 296), and extension filters (311, 325).

use anvil_core::diff::file_kinds::path_file_kinds;

#[test]
fn recognizes_conventional_tests_fixtures_helpers_and_generated_artifacts_conservatively() {
    for path in [
        "foo.test.ts",
        "foo.spec.tsx",
        "x_test.go",
        "test_foo.py",
        "FooTest.java",
        "src/test/java/helper.java",
        "tests/fixtures/data.json",
        "__tests__/helpers.ts",
        "__snapshots__/foo.snap",
    ] {
        assert!(path_file_kinds(path).test.value, "{path}");
    }
    for path in [
        "src/contest.ts",
        "src/latest.rs",
        "src/testimony.ts",
        "benchmarks/query.rs",
        "examples/demo.ts",
        "jest.config.ts",
        "playwright.config.ts",
        "fixtures/real.json",
    ] {
        assert!(!path_file_kinds(path).test.value, "{path}");
    }
    for path in [
        "Cargo.lock",
        "nested/package-lock.json",
        "x.min.js",
        "x.js.map",
        "code.generated.cs",
        "foo.pb.go",
        "lib/api_pb2.py",
        "__snapshots__/x.snap",
    ] {
        assert!(path_file_kinds(path).generated.value, "{path}");
    }
    for path in [
        "vendor/lib.c",
        "dist/README.md",
        "big-data.csv",
        "src/parser.ts",
        "src/generatedness.ts",
    ] {
        assert!(!path_file_kinds(path).generated.value, "{path}");
    }
}
