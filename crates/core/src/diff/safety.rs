//! What a diff always shows, whatever the reader hides: a line with a hidden or direction-changing character (the
//! "Trojan Source" attack hides code in comments and whitespace that way), and every change in a security-sensitive
//! file. Ported from the donor's `lib/noise-safety.ts`; its list of files is widened with the workflow folders of
//! Forgejo and Gitea and the word `access`. Its rule on lock files is not here: a lock file stays one bar, which names
//! the risk (`lock_summary.rs`).

use std::collections::HashSet;
use std::sync::OnceLock;

use regex::Regex;

use crate::code::import_noise::numbered;
use crate::diff::gaps::{GapHunk, RowKind, Side};

fn regex(cell: &'static OnceLock<Regex>, pattern: &str) -> &'static Regex {
    cell.get_or_init(|| Regex::new(pattern).expect("a valid pattern"))
}

/// Bidirectional controls and zero-width characters, a byte order mark among them.
pub fn has_hidden_characters(text: &str) -> bool {
    text.chars().any(|c| {
        matches!(c, '\u{061C}' | '\u{200B}'..='\u{200F}' | '\u{202A}'..='\u{202E}' | '\u{2060}'..='\u{2064}' | '\u{2066}'..='\u{2069}' | '\u{FEFF}')
    })
}

/// Files that decide what runs, who gets in, or where packages come from: CI, containers, registries, keys, and code
/// for sign-in, permissions and secrets.
pub fn sensitive_path(path: &str) -> bool {
    static CI: OnceLock<Regex> = OnceLock::new();
    static NAME: OnceLock<Regex> = OnceLock::new();
    static WORD: OnceLock<Regex> = OnceLock::new();
    let name = path.rsplit('/').next().unwrap_or(path);
    regex(
        &CI,
        r"^\.(?:(?:github|forgejo|gitea)/(?:workflows|actions)|circleci|buildkite)/",
    )
    .is_match(path)
        || regex(
            &NAME,
            r"(?i)^(?:\.gitlab-ci\.yml|azure-pipelines\.yml|bitbucket-pipelines\.yml|jenkinsfile|codeowners|\.gitattributes|(?:dockerfile|containerfile)(?:\..*)?|.*\.dockerfile|\.npmrc|\.yarnrc(?:\.yml)?|\.pypirc|pip\.conf|.*\.(?:pem|key|p12|pfx))$",
        )
        .is_match(name)
        || path.split('/').any(|part| {
            regex(
                &WORD,
                r"(?i)^(?:access|auth|authn|authz|authentication|authorization|oauth|oauth2|crypto|cryptography|security|permissions?|secrets?|credentials?)(?:$|[-_.])",
            )
            .is_match(part)
        })
}

/// The changed lines of a file's diff that nothing hides or dims: all of them in a security-sensitive file, or in a
/// `package.json` whose change touches an install script; else each with a hidden character.
pub fn always_shown(path: &str, hunks: &[GapHunk]) -> HashSet<(Side, i64)> {
    static INSTALL: OnceLock<Regex> = OnceLock::new();
    let changed: Vec<(Side, i64, String)> = hunks
        .iter()
        .flat_map(numbered)
        .filter_map(|row| match row.kind {
            RowKind::Add => Some((Side::After, row.new_line?, row.text)),
            RowKind::Del => Some((Side::Before, row.old_line?, row.text)),
            RowKind::Context => None,
        })
        .collect();
    let install = regex(
        &INSTALL,
        r#""(?:preinstall|install|postinstall|prepare|prepublish)"\s*:"#,
    );
    let all = sensitive_path(path)
        || (path
            .rsplit('/')
            .next()
            .is_some_and(|name| name.eq_ignore_ascii_case("package.json"))
            && changed.iter().any(|(_, _, text)| install.is_match(text)));
    changed
        .into_iter()
        .filter(|(_, line, text)| {
            // A byte order mark that starts the file is an ordinary one.
            let text = match line {
                1 => text.strip_prefix('\u{FEFF}').unwrap_or(text),
                _ => text,
            };
            all || has_hidden_characters(text)
        })
        .map(|(side, line, _)| (side, line))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::diff::gaps::parse_patch;

    #[test]
    fn sensitive_files_are_known_by_folder_name_and_word() {
        for p in [
            ".github/workflows/ci.yml",
            ".forgejo/workflows/main.yml",
            ".gitea/workflows/main.yml",
            ".gitlab-ci.yml",
            "ops/Dockerfile",
            "ops/Dockerfile.dev",
            "web/api.dockerfile",
            ".npmrc",
            "certs/server.KEY",
            "crates/server/src/access.rs",
            "crates/server/src/access/http.rs",
            "src/auth-token.ts",
            "src/crypto/hash.go",
            "permission_checks.py",
        ] {
            assert!(sensitive_path(p), "{p}");
        }
        for p in [
            "src/accessibility.ts",
            "src/author.rs",
            "src/keyboard.ts",
            "docs/workflows/ci.yml",
            "monkey",
            "src/secretary.py",
        ] {
            assert!(!sensitive_path(p), "{p}");
        }
    }

    #[test]
    fn a_hidden_character_shows_its_line_and_an_install_script_its_whole_file() {
        let hunks = parse_patch(
            "@@ -1,3 +1,3 @@\n-\u{FEFF}a\n-b\u{FEFF}\n+\u{FEFF}a \n+b\u{202E}\n \u{200B}same\n",
        );
        assert_eq!(
            always_shown("a.ts", &hunks),
            HashSet::from([(Side::Before, 2), (Side::After, 2)])
        );
        let script = parse_patch("@@ -1,2 +1,2 @@\n-a\n-b\n+a \n+\"postinstall\": \"x\"\n");
        assert_eq!(always_shown("web/package.json", &script).len(), 4);
        assert!(always_shown("web/other.json", &script).is_empty());
    }
}
