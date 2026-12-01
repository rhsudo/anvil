//! Golden-file helpers for ported tests. Fixtures are frozen: nothing here writes them.
#![allow(dead_code)]

use std::path::PathBuf;

pub fn fixtures_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures")
}

pub fn fixture_path(rel: &str) -> PathBuf {
    fixtures_dir().join(rel)
}

pub fn read_fixture(rel: &str) -> Vec<u8> {
    std::fs::read(fixture_path(rel)).unwrap_or_else(|e| panic!("fixture {rel}: {e}"))
}

pub fn read_fixture_str(rel: &str) -> String {
    String::from_utf8(read_fixture(rel))
        .unwrap_or_else(|e| panic!("fixture {rel} is not UTF-8: {e}"))
}

/// Panics unless `actual` equals the fixture byte for byte. A mismatch is a port bug, never a reason to edit the fixture.
pub fn assert_golden(rel: &str, actual: impl AsRef<[u8]>) {
    let expected = read_fixture(rel);
    let actual = actual.as_ref();
    if expected == actual {
        return;
    }
    let (e, a) = (
        String::from_utf8_lossy(&expected),
        String::from_utf8_lossy(actual),
    );
    let line = e
        .lines()
        .zip(a.lines())
        .position(|(x, y)| x != y)
        .unwrap_or_else(|| e.lines().count().min(a.lines().count()));
    panic!(
        "golden mismatch in {rel} at line {}:\n  expected: {:?}\n  actual:   {:?}\n  ({} vs {} bytes)",
        line + 1,
        e.lines().nth(line).unwrap_or("<end>"),
        a.lines().nth(line).unwrap_or("<end>"),
        expected.len(),
        actual.len(),
    );
}
