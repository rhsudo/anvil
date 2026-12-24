//! Local changes (G14), ported from the donor's `tests/local-work-changes.test.ts` (newFilePatch, Git's ref rules),
//! `tests/local-explanation.test.ts` (secret names, scanner rules, privacy by status) and `tests/git-lfs.test.ts`
//! (pointer parsing). Plus the six compare modes, which are Anvil's (the user's choice from Plannotator's list).
//! Not ported: PR bases and forks, viewed versions, explanation options and section keeping (no local explanation
//! update), LFS downloads; the server tests run real repositories for the rest of local-work-changes.

use anvil_core::diff::git_lfs::{lfs_size, parse_lfs_pointer};
use anvil_core::local::changes::*;
use anvil_core::local::secrets::*;

#[test]
fn new_file_patch_writes_the_patch_git_writes_for_a_new_file() {
    assert_eq!(
        new_file_patch(b"a\nb\n"),
        (Some("@@ -0,0 +1,2 @@\n+a\n+b".into()), 2)
    );
    assert_eq!(
        new_file_patch(b"only"),
        (
            Some("@@ -0,0 +1 @@\n+only\n\\ No newline at end of file".into()),
            1
        )
    );
    assert_eq!(new_file_patch(&[0, 1, 2]), (None, 0));
    assert_eq!(
        untracked_diff("n.txt", b"x\n"),
        "diff --git a/n.txt b/n.txt\nnew file mode 100644\n--- /dev/null\n+++ b/n.txt\n@@ -0,0 +1 @@\n+x\n"
    );
    assert!(untracked_diff("p.bin", &[0, 1]).contains("Binary files /dev/null and b/p.bin differ"));
}

#[test]
fn branch_names_follow_gits_ref_rules() {
    for ok in [
        "feature/x",
        "fix+1",
        "issue#12",
        "me@work",
        "a,b",
        "ünïcode",
        "origin/release-1.2",
    ] {
        assert!(valid_ref_name(ok), "{ok}");
    }
    for bad in [
        "-x", "a..b", "a@{1}", "@", "a b", "a~1", "a^", "a:b", "a?", "a*", "a[", "a\\b", "a/",
        "/a", "a//b", ".a", "a/.b", "a.lock", "a.", "tab\tx", "",
    ] {
        assert!(!valid_ref_name(bad), "{bad:?}");
    }
    assert!(valid_sha("abc1234") && !valid_sha("abc12") && !valid_sha("-abc1234"));
}

#[test]
fn each_mode_compares_its_two_sides() {
    let c = |s: &str| Rev::Commit(s.into());
    assert_eq!(sides(Mode::All, "mb", "h"), (c("mb"), Rev::WorkTree));
    assert_eq!(sides(Mode::Committed, "mb", "h"), (c("mb"), c("h")));
    assert_eq!(sides(Mode::Uncommitted, "h", "h"), (c("h"), Rev::WorkTree));
    assert_eq!(sides(Mode::Staged, "h", "h"), (c("h"), Rev::Index));
    assert_eq!(sides(Mode::Unstaged, "h", "h"), (Rev::Index, Rev::WorkTree));
    assert_eq!(sides(Mode::LastCommit, "p", "h"), (c("p"), c("h")));
    assert_eq!(diff_args(&c("h"), &Rev::Index), ["--cached", "h"]);
    assert_eq!(diff_args(&Rev::Index, &Rev::WorkTree), Vec::<String>::new());
    let untracked: Vec<&str> = MODES
        .iter()
        .filter(|m| takes_untracked(**m))
        .map(|m| m.name())
        .collect();
    assert_eq!(untracked, ["all", "uncommitted", "unstaged"]);
    assert_eq!(Mode::parse(""), Some(Mode::All));
    assert_eq!(Mode::parse("last-commit"), Some(Mode::LastCommit));
    assert_eq!(Mode::parse("nope"), None);
    assert_eq!(
        local_subject(Mode::All, "feature-x", "main"),
        "feature-x vs main"
    );
    assert_eq!(
        local_subject(Mode::Uncommitted, "main", "main"),
        "Uncommitted on main"
    );
}

// Built at run time, so this file never holds a string a secret scanner would flag.
fn fake(parts: &[&str]) -> String {
    parts.concat()
}

#[test]
fn secret_like_file_names_are_flagged_by_their_base_name() {
    for name in [
        ".env",
        ".env.local",
        "config/.env.production",
        "certs/server.pem",
        "tls.KEY",
        "id_rsa",
        "id_rsa.pub",
        "home/.ssh/id_ed25519",
        "credentials",
        "credentials.json",
        "aws/credentials.csv",
        "signing.p12",
        "cert.pfx",
        "release.keystore",
        ".npmrc",
        ".netrc",
    ] {
        assert!(secret_name_reason(name).is_some(), "{name}");
    }
    for name in [
        "src/env.ts",
        "environment.md",
        "keys.ts",
        "id_utils.ts",
        "monkey.txt",
        "docs/credential-flow.md",
        "a.pem.md",
    ] {
        assert_eq!(secret_name_reason(name), None, "{name}");
    }
    assert_eq!(
        secret_name_reason(".env.local").unwrap(),
        "Secret-like file name (.env*)"
    );
}

#[test]
fn secret_scanner_rules_flag_credentials_in_content() {
    let aws = fake(&["AK", "IA", &"Q".repeat(16)]);
    let token = fake(&["gh", "p_", &"a1B2".repeat(9)]);
    let key = fake(&["-----BEGIN ", "OPENSSH PRIVATE KEY-----"]);
    let slack = fake(&["xo", "xb-", "1234567890-abcdef"]);
    let stripe = fake(&["sk", "_live_", &"Z".repeat(24)]);
    let anthropic = fake(&["sk-", "ant-", &"k".repeat(30)]);
    let says = |t: &str| secret_content_reason(t).unwrap_or_default();
    assert_eq!(
        says(&format!("key = \"{aws}\"")),
        "Looks like it contains an AWS access key"
    );
    assert_eq!(
        says(&format!("token: {token}")),
        "Looks like it contains an access token"
    );
    assert_eq!(
        says(&format!("+{key}\n+abc")),
        "Looks like it contains a private key"
    );
    assert_eq!(says(&slack), "Looks like it contains a Slack token");
    assert_eq!(says(&stripe), "Looks like it contains a Stripe live key");
    assert_eq!(
        says(&anthropic),
        "Looks like it contains an Anthropic API key"
    );
    assert_eq!(
        says(&format!("aws_secret_access_key = {}", "w".repeat(40))),
        "Looks like it contains an AWS secret key"
    );
    for text in [
        "const AKIA = 1; // AWS key prefix",
        "export const ghp = \"ghp_\" + token;",
        "-----BEGIN PUBLIC KEY-----",
        &format!("sk_test_{}", "Z".repeat(24)),
        "Set ACCESS_TOKEN in your shell.",
    ] {
        assert_eq!(secret_content_reason(text), None, "{text}");
    }
}

#[test]
fn new_files_are_checked_by_name_and_content_changed_files_by_the_lines_they_add() {
    let token = fake(&["gh", "p_", &"a1B2".repeat(9)]);
    let stripe = fake(&["sk", "_live_", &"Z".repeat(24)]);
    let p = |path: &str, s: Status, patch: Option<&str>| privacy_reason(path, s, patch, false);
    assert_eq!(
        p(".env", Status::Added, Some("+A=1")).unwrap(),
        "Secret-like file name (.env*)"
    );
    assert_eq!(
        p("src/a.ts", Status::Added, Some("+export const a = 1;")),
        None
    );
    assert_eq!(
        p(
            "src/a.ts",
            Status::Added,
            Some(&format!("+const k = '{token}';"))
        )
        .unwrap(),
        "Looks like it contains an access token"
    );
    assert_eq!(
        p("logo.png", Status::Added, None).unwrap(),
        UNCHECKED_REASON,
        "fail closed: no text"
    );
    assert_eq!(
        privacy_reason("empty.txt", Status::Added, None, true),
        None,
        "an empty file holds nothing"
    );
    assert!(
        privacy_reason(".env", Status::Added, None, true).is_some(),
        "the name still counts"
    );
    let modified = |patch: &str| p("config/settings.ts", Status::Modified, Some(patch));
    assert_eq!(
        modified(&format!(
            "@@ -1,2 +1,3 @@\n const a = 1;\n+const key = '{stripe}';"
        ))
        .unwrap(),
        "Has lines that look like a Stripe live key"
    );
    assert_eq!(
        modified(&format!(
            "@@ -1,2 +1,1 @@\n-const key = '{stripe}';\n const a = 1;"
        ))
        .unwrap(),
        "Has lines that look like a Stripe live key",
        "a removed line is in the patch pi would read"
    );
    assert_eq!(
        modified(&format!(
            "@@ -1,2 +1,2 @@\n const key = '{stripe}';\n-a\n+b"
        ))
        .unwrap(),
        "Has lines that look like a Stripe live key",
        "so is a context line"
    );
    assert_eq!(
        p("logo.png", Status::Modified, None).unwrap(),
        UNCHECKED_REASON,
        "fail closed: a changed file without a text patch"
    );
    assert_eq!(
        privacy_reason("new.txt", Status::Renamed, None, true),
        None,
        "a pure rename has no content"
    );
    assert_eq!(
        p("keys/.env", Status::Renamed, Some("")).unwrap(),
        "Secret-like file name (.env*)"
    );
    assert_eq!(
        p(
            "config/old.ts",
            Status::Deleted,
            Some(&format!("@@ -1 +0,0 @@\n-const key = '{stripe}';"))
        )
        .unwrap(),
        "Has lines that look like a Stripe live key",
        "a deleted file's patch is its old content"
    );
}

#[test]
fn a_secret_named_file_is_withheld_whatever_its_status() {
    let p = |path: &str, s: Status, patch: Option<&str>| privacy_reason(path, s, patch, false);
    for (status, patch) in [
        (Status::Added, "+PASSWORD=hunter2"),
        (Status::Modified, "+PASSWORD=hunter2"),
        (Status::Renamed, "+PASSWORD=hunter2"),
        (Status::Deleted, "-PASSWORD=hunter2"),
    ] {
        assert_eq!(
            p("app/.env", status, Some(patch)).as_deref(),
            Some("Secret-like file name (.env*)"),
            "{status:?}"
        );
    }
    assert_eq!(
        p(".env", Status::Deleted, None),
        None,
        "nothing of it is sent"
    );
    let token = fake(&["gh", "p_", &"a1B2".repeat(9)]);
    for name in [
        ".env.example",
        "app/.env.production.sample",
        ".env.template",
        ".env.DIST",
    ] {
        assert_eq!(
            p(name, Status::Modified, Some("+PASSWORD=")),
            None,
            "{name}: a template is meant to be read"
        );
        assert_eq!(
            p(name, Status::Modified, Some(&format!("+TOKEN={token}"))).unwrap(),
            "Has lines that look like an access token",
            "{name}: its content still counts"
        );
    }
    assert!(secret_name_reason(".env.example.local").is_some());
}

#[test]
fn lfs_pointers_require_the_v1_signature_sha256_oid_and_a_safe_size() {
    let oid = "a".repeat(64);
    let text =
        format!("version https://git-lfs.example.com/spec/v1\noid sha256:{oid}\nsize 12345\n");
    let p = parse_lfs_pointer(&text).unwrap();
    assert_eq!((p.oid.as_str(), p.size), (oid.as_str(), 12345));
    assert!(parse_lfs_pointer(&text.replace('\n', "\r\n")).is_some());
    for bad in [
        "hello".to_string(),
        text.replace("sha256:", "sha1:"),
        text.replace("size 12345", "size -1"),
        text.replace("size 12345", "size 9007199254740992"),
        format!("{text}size 1\n"),
        "x".repeat(1025),
    ] {
        assert!(parse_lfs_pointer(&bad).is_none(), "{bad}");
    }
    assert_eq!(lfs_size(12 * 1024 * 1024), "12.0 MB");
}
