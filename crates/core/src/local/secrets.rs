//! Files kept away from pi (G14), from the donor's `lib/local-explanation.ts`: a file that looks like it holds a
//! secret, by name or by content, is never sent; one that cannot be checked is left out too (fail closed). Used by the
//! Guide, the chat context and any later client of `review_context`.
//!
//! One donor rule is left out: the fine-grained token prefix of the old code host spells its name, which Anvil's
//! banned-word check refuses; its classic `gh?_` tokens are still caught.

use regex::Regex;
use std::sync::LazyLock;

/// File names that hold secrets more often than not, matched against the base name.
static SECRET_NAMES: LazyLock<Vec<(Regex, &str)>> = LazyLock::new(|| {
    [
        (r"(?i)^\.env(\..*)?$", ".env*"),
        (r"(?i)\.pem$", "*.pem"),
        (r"(?i)\.key$", "*.key"),
        (r"(?i)^id_(rsa|dsa|ecdsa|ed25519)(\b|_|\.|$)", "SSH key"),
        (r"(?i)^credentials", "credentials*"),
        (r"(?i)\.p12$", "*.p12"),
        (r"(?i)\.pfx$", "*.pfx"),
        (r"(?i)\.(jks|keystore)$", "keystore"),
        (r"(?i)^\.(netrc|npmrc|pypirc|pgpass)$", "credentials file"),
    ]
    .into_iter()
    .map(|(p, l)| (Regex::new(p).expect("a name rule"), l))
    .collect()
});

/// `.env` templates, committed to be read: only their content is checked.
static ENV_TEMPLATE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)^\.env(\..+)?\.(example|sample|template|dist)$").expect("a name rule")
});

/// Secret-scanner rules: patterns that are almost never anything but a live credential.
static SECRET_CONTENT: LazyLock<Vec<(Regex, &str)>> = LazyLock::new(|| {
    [
        (
            r"-----BEGIN (?:[A-Z]+ )*PRIVATE KEY(?: BLOCK)?-----",
            "a private key",
        ),
        (r"\b(?:AKIA|ASIA)[0-9A-Z]{16}\b", "an AWS access key"),
        (
            r#"(?i)aws_secret_access_key\s*[:=]\s*["']?[A-Za-z0-9/+=]{40}\b"#,
            "an AWS secret key",
        ),
        (r"\bgh[pousr]_[A-Za-z0-9]{36,}\b", "an access token"),
        (r"\bxox[abposr]-[A-Za-z0-9-]{10,}", "a Slack token"),
        (r"\b[sr]k_live_[A-Za-z0-9]{20,}\b", "a Stripe live key"),
        (r"\bAIza[0-9A-Za-z_-]{35}\b", "a Google API key"),
        (r"\bsk-ant-[A-Za-z0-9_-]{20,}", "an Anthropic API key"),
        (r"\bsk-(?:proj-)?[A-Za-z0-9_-]{40,}", "an OpenAI API key"),
        (r"\bnpm_[A-Za-z0-9]{36}\b", "an npm token"),
    ]
    .into_iter()
    .map(|(p, l)| (Regex::new(p).expect("a content rule"), l))
    .collect()
});

fn base_name(path: &str) -> &str {
    path.rsplit(['/', '\\']).next().unwrap_or(path)
}

/// Why a file name looks like a secret.
pub fn secret_name_reason(path: &str) -> Option<String> {
    let name = base_name(path);
    if ENV_TEMPLATE.is_match(name) {
        return None;
    }
    SECRET_NAMES
        .iter()
        .find(|(r, _)| r.is_match(name))
        .map(|(_, l)| format!("Secret-like file name ({l})"))
}

fn content_hit(text: &str) -> Option<&'static str> {
    SECRET_CONTENT
        .iter()
        .find(|(r, _)| r.is_match(text))
        .map(|(_, l)| *l)
}

/// Why a text looks like it holds a secret.
pub fn secret_content_reason(text: &str) -> Option<String> {
    content_hit(text).map(|l| format!("Looks like it contains {l}"))
}

pub const UNCHECKED_REASON: &str =
    "Could not be checked for secrets (binary, large, or unreadable)";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Status {
    Added,
    Modified,
    Deleted,
    Renamed,
}

/// Why this file stays out of what pi is sent; `None` to send it. Every file is checked by name (a renamed one by its
/// new name: the caller checks the old one) and by every line of its patch, since pi reads removed and context lines
/// too (the donor checked the names of new and renamed files only, and only added lines). One without a text patch is
/// left out unchecked, unless known empty or deleted.
pub fn privacy_reason(
    path: &str,
    status: Status,
    patch: Option<&str>,
    empty: bool,
) -> Option<String> {
    if status == Status::Deleted && patch.is_none() {
        // Nothing of the file is sent.
        return None;
    }
    if let Some(r) = secret_name_reason(path) {
        return Some(r);
    }
    if status == Status::Added {
        if empty {
            return None;
        }
        return match patch {
            None => Some(UNCHECKED_REASON.into()),
            Some(p) => secret_content_reason(p),
        };
    }
    // Fail closed without a text patch, unless there is no content at all (a pure rename, a mode change).
    let Some(patch) = patch else {
        return (!empty).then(|| UNCHECKED_REASON.into());
    };
    content_hit(patch).map(|l| format!("Has lines that look like {l}"))
}
