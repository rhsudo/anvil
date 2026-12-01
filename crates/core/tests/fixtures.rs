mod support;

use std::{collections::BTreeSet, path::Path};

use sha2::{Digest, Sha256};
use support::*;

const UNLISTED: [&str; 2] = ["MANIFEST.sha256", "DROPPED.txt"];

fn files(dir: &Path, root: &Path, out: &mut BTreeSet<String>) {
    for entry in std::fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            files(&path, root, out);
        } else {
            out.insert(
                path.strip_prefix(root)
                    .unwrap()
                    .to_string_lossy()
                    .replace('\\', "/"),
            );
        }
    }
}

#[test]
fn fixtures_match_the_frozen_manifest() {
    let manifest = read_fixture_str("MANIFEST.sha256");
    let mut listed = BTreeSet::new();
    for line in manifest.lines() {
        let (hash, rel) = line
            .split_once("  ")
            .expect("manifest line: <sha256>  <path>");
        let actual: String = Sha256::digest(read_fixture(rel))
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect();
        assert_eq!(actual, hash, "fixture {rel} changed; fixtures are frozen");
        listed.insert(rel.to_string());
    }
    let mut on_disk = BTreeSet::new();
    files(&fixtures_dir(), &fixtures_dir(), &mut on_disk);
    on_disk.retain(|f| !UNLISTED.contains(&f.as_str()));
    let extra: Vec<_> = on_disk.difference(&listed).collect();
    let missing: Vec<_> = listed.difference(&on_disk).collect();
    assert!(
        extra.is_empty() && missing.is_empty(),
        "not in manifest: {extra:?}; missing: {missing:?}"
    );
}

/// Any frozen fixture will do: take the first one listed.
fn some_fixture() -> String {
    let manifest = read_fixture_str("MANIFEST.sha256");
    manifest
        .lines()
        .next()
        .unwrap()
        .split_once("  ")
        .unwrap()
        .1
        .to_string()
}

#[test]
fn golden_accepts_identical_bytes() {
    let rel = some_fixture();
    assert_golden(&rel, read_fixture(&rel));
}

#[test]
#[should_panic(expected = "golden mismatch")]
fn golden_rejects_a_one_byte_change() {
    let rel = some_fixture();
    let mut bytes = read_fixture(&rel);
    bytes[0] ^= 1;
    assert_golden(&rel, bytes);
}
